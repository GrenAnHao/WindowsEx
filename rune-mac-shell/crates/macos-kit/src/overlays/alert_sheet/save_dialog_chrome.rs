//! Shared chrome, form inputs, popups, disclosure button, and footer for [`super::MacSaveDialog`].

use rune::{Color, El, Icon, TextStyle, el, icon, row, spacer, text};

use crate::icons::MacIcon;
use crate::materials::apply_focus_ring_state;
use crate::theme::{ControlState, MacTheme};
use crate::tokens::ControlBgRole;
use crate::tokens::typography::{FONT_WEIGHT_MEDIUM, MacTextRole, MacTypography};

use super::save_dialog::SaveDialogButtonMetrics;
use super::shared::build_overlay_button;

pub(super) struct SaveDialogStyles {
    pub hairline: f32,
    pub body_style: TextStyle,
    pub sub_style: TextStyle,
    pub form_label_tight: TextStyle,
    pub form_label_normal: TextStyle,
    pub field_bg: Color,
    pub field_border: Color,
    pub popup_bg: Color,
}

impl SaveDialogStyles {
    pub(super) fn resolve(theme: &MacTheme) -> Self {
        let palette = theme.palette();
        let body_style = MacTypography::style(MacTextRole::Body, false);
        let sub_style = MacTypography::style(MacTextRole::Subheadline, false);
        // Official `Small` right-aligned form labels: `13pt Medium (510) lh 14`, `ls = -2%` (`-0.26`).
        let form_label_tight = TextStyle {
            weight: FONT_WEIGHT_MEDIUM,
            line_height: 14.0,
            ..body_style
        }
        .tracking(-0.26);
        let form_label_normal = TextStyle {
            weight: FONT_WEIGHT_MEDIUM,
            line_height: 14.0,
            ..body_style
        };

        let field_bg = if theme.reduce_transparency {
            theme.surface_fill()
        } else if theme.dark {
            Color::BLACK.alpha(0.28)
        } else {
            Color::WHITE
        };
        let field_border = if theme.high_contrast {
            palette.label_secondary
        } else if theme.dark {
            Color::WHITE.alpha(0.14)
        } else {
            Color::BLACK.alpha(0.14)
        };
        let popup_bg = if theme.reduce_transparency {
            theme.surface_fill()
        } else if theme.dark {
            Color::WHITE.alpha(0.10)
        } else {
            Color::BLACK.alpha(0.06)
        };

        Self {
            hairline: theme.hairline_dip(),
            body_style,
            sub_style,
            form_label_tight,
            form_label_normal,
            field_bg,
            field_border,
            popup_bg,
        }
    }
}

pub(super) fn make_focused_field(
    value: String,
    field_w: f32,
    styles: &SaveDialogStyles,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    let inner = row()
        .w(field_w)
        .h(24.0)
        .px(8.0)
        .gap(2.0)
        .center_y()
        .radius(6.0)
        .continuous_corners()
        .fill(styles.field_bg)
        .border(styles.hairline, styles.field_border)
        .child(
            text(value)
                .font(styles.body_style)
                .color(palette.label_primary)
                .truncate(),
        )
        .child(
            el().w(1.5)
                .h(16.0)
                .radius(1.0)
                .fill(theme.accent_color())
                .a11y_hidden(),
        );
    apply_focus_ring_state(inner, true, Some(6.0), theme)
}

pub(super) fn make_plain_field(
    value: String,
    placeholder: &str,
    field_w: f32,
    styles: &SaveDialogStyles,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    let is_empty = value.is_empty();
    row()
        .w(field_w)
        .h(24.0)
        .px(8.0)
        .center_y()
        .radius(6.0)
        .continuous_corners()
        .fill(styles.field_bg)
        .border(styles.hairline, styles.field_border)
        .child(
            text(if is_empty {
                placeholder.to_string()
            } else {
                value
            })
            .font(styles.body_style)
            .color(if is_empty {
                palette.label_tertiary
            } else {
                palette.label_primary
            })
            .truncate(),
        )
}

pub(super) fn make_popup(
    leading_icon: Option<&'static Icon>,
    label: String,
    popup_w: f32,
    styles: &SaveDialogStyles,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    let mut pill = row()
        .w(popup_w)
        .h(24.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(6.0)
        .continuous_corners()
        .fill(styles.popup_bg);
    if let Some(ic) = leading_icon {
        pill = pill.child(icon(ic, 13.0).color(theme.accent_color()));
    }
    pill = pill
        .child(
            text(label)
                .font(styles.body_style)
                .color(palette.label_primary)
                .truncate()
                .grow(1.0),
        )
        .child(icon(&MacIcon::CHEVRON_UP_DOWN, 10.5).color(palette.label_secondary));
    if theme.high_contrast {
        pill = pill.border(styles.hairline, styles.field_border);
    }
    pill
}

pub(super) fn make_disclosure_btn(
    expanded: bool,
    styles: &SaveDialogStyles,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    let mut btn = row()
        .size(24.0, 24.0)
        .center()
        .radius(6.0)
        .continuous_corners()
        .fill(styles.popup_bg)
        .child(
            icon(
                if expanded {
                    &MacIcon::CHEVRON_UP
                } else {
                    &MacIcon::CHEVRON_DOWN
                },
                10.5,
            )
            .color(palette.label_secondary),
        );
    if theme.high_contrast {
        btn = btn.border(styles.hairline, styles.field_border);
    }
    btn
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_save_dialog_footer(
    kp: &str,
    new_folder_visible: bool,
    new_folder_str: String,
    delete_label: Option<String>,
    cancel_str: String,
    save_str: String,
    btn_metrics: SaveDialogButtonMetrics,
    on_new_folder: Option<Box<dyn FnOnce(El) -> El>>,
    on_delete: Option<Box<dyn FnOnce(El) -> El>>,
    on_cancel: Option<Box<dyn FnOnce(El) -> El>>,
    on_save: Option<Box<dyn FnOnce(El) -> El>>,
    theme: &MacTheme,
) -> El {
    // Shared `56pt` footer (`pt=12, px=20, pb=20`, `gap=8`, `24pt r=6 px=16` buttons, `T5-P0-03`).
    let mut footer = row()
        .key(format!("{kp}-footer"))
        .w_full()
        .h(56.0)
        .pt(12.0)
        .px(20.0)
        .pb(20.0)
        .gap(8.0)
        .center_y();

    if new_folder_visible {
        footer = footer.child(build_overlay_button(
            format!("{kp}-new-folder"),
            new_folder_str,
            ControlBgRole::Bordered,
            ControlState::Rest,
            btn_metrics.button_height,
            btn_metrics.button_radius,
            btn_metrics.button_padding_x,
            None,
            true,
            FONT_WEIGHT_MEDIUM,
            theme,
            on_new_folder,
        ));
    }

    if let Some(del_label) = delete_label {
        footer = footer.child(build_overlay_button(
            format!("{kp}-delete"),
            del_label,
            ControlBgRole::Destructive,
            ControlState::Rest,
            btn_metrics.button_height,
            btn_metrics.button_radius,
            btn_metrics.button_padding_x,
            None,
            true,
            FONT_WEIGHT_MEDIUM,
            theme,
            on_delete,
        ));
    }

    let cancel_btn = build_overlay_button(
        format!("{kp}-cancel"),
        cancel_str,
        ControlBgRole::Bordered,
        ControlState::Rest,
        btn_metrics.button_height,
        btn_metrics.button_radius,
        btn_metrics.button_padding_x,
        Some(btn_metrics.cancel_width),
        false,
        FONT_WEIGHT_MEDIUM,
        theme,
        on_cancel,
    );
    let save_btn = build_overlay_button(
        format!("{kp}-save"),
        save_str,
        ControlBgRole::Prominent,
        ControlState::Rest,
        btn_metrics.button_height,
        btn_metrics.button_radius,
        btn_metrics.button_padding_x,
        Some(btn_metrics.save_width),
        false,
        FONT_WEIGHT_MEDIUM,
        theme,
        on_save,
    );
    footer.child(spacer()).child(cancel_btn).child(save_btn)
}
