//! Section 5: Grouped Form & Group Box.

use macos_kit::containers::{
    FormLeadingAccessory, FormTrailingAccessory, MacFormBadge, MacFormBadgeSize, MacFormRow,
    MacGroupBox, MacGroupedForm,
};
use macos_kit::controls::{ButtonRole, MacButton, MacSwitch};
use macos_kit::icons::MacIcon;
use macos_kit::tokens::colors::MacAccent;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use macos_kit::ControlSize;
use rune::{El, el, row, text};

use crate::stage::stage_card;
use crate::state::StudioState;

/// Grouped Form & Group Box with icon badges, switches, and navigation disclosures.
pub(super) fn forms_card(state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();

    let grouped_form = MacGroupedForm::new()
        .key("cont-grouped-form")
        .header(theme.tr("System Settings", "系统设置"))
        .footer(theme.tr(
            "Grouped form rows combine icon badges, status summaries, switches, and navigation disclosures.",
            "分组表单整合图标徽章、状态摘要、开关与层级跳转指示。",
        ))
        .row(
            MacFormRow::new("Wi-Fi")
                .key("cont-form-wifi")
                .subtitle(if state.container_form_wifi {
                    theme.tr("Tahoe-5G (Connected)", "Tahoe-5G（已连接）")
                } else {
                    theme.tr("Off", "已关闭")
                })
                .badge(MacFormBadge::new(
                    &MacIcon::WIFI,
                    MacAccent::Blue.color(theme.dark, theme.high_contrast),
                ))
                .trailing(
                    MacSwitch::new(state.container_form_wifi)
                        .key("cont-form-wifi-sw")
                        .label("Wi-Fi")
                        .hide_label()
                        .on_toggle(|s: &mut StudioState| {
                            s.container_form_wifi = !s.container_form_wifi;
                        })
                        .build(theme),
                ),
        )
        .row(
            MacFormRow::new(theme.tr("Notifications", "通知"))
                .key("cont-form-notif")
                .detail(if state.container_form_notifications {
                    theme.tr("Banners & Stacks", "横幅与叠放")
                } else {
                    theme.tr("Muted", "已静音")
                })
                .badge(
                    MacFormBadge::new(
                        &MacIcon::BELL,
                        MacAccent::Red.color(theme.dark, theme.high_contrast),
                    )
                    .size(MacFormBadgeSize::Small),
                )
                .chevron(true)
                .on_press(|s: &mut StudioState| {
                    s.container_form_notifications = !s.container_form_notifications;
                }),
        )
        .row(
            MacFormRow::new(theme.tr("Privacy & Security", "隐私与安全性"))
                .key("cont-form-privacy")
                .leading_accessory(FormLeadingAccessory::DisclosureWithSmallIcon {
                    expanded: true,
                    badge: MacFormBadge::new(
                        &MacIcon::LOCK,
                        MacAccent::Green.color(theme.dark, theme.high_contrast),
                    ),
                })
                .trailing_accessory(FormTrailingAccessory::DetailWithInfo(
                    theme.tr("Protected", "已保护").to_owned(),
                )),
        )
        .build(theme);

    let group_box = MacGroupBox::new()
        .key("cont-group-box")
        .title(theme.tr("Preferences Group", "偏好设置分组"))
        .header_accessory(
            MacButton::new(theme.tr("Reset", "重置"))
                .key("cont-gb-reset")
                .size(ControlSize::Small)
                .role(ButtonRole::Default)
                .on_press(|s: &mut StudioState| {
                    s.container_form_wifi = true;
                    s.container_form_notifications = true;
                })
                .build(theme),
        )
        .child(
            text(theme.tr(
                "Use a subtle inset group box to cluster related settings and actions inside a window.",
                "使用轻盈内嵌分组容器承载一组关联的设置与操作。",
            ))
            .font(MacTypography::style(MacTextRole::Footnote, false))
            .color(palette.label_secondary)
            .wrap(),
        )
        .build(theme);

    stage_card(
        theme.tr("Grouped Form & Group Box", "分组表单与分组容器"),
        None,
        theme,
        row()
            .w_full()
            .gaps(16.0, 12.0)
            .flex_wrap()
            .items_start()
            .child(el().w(380.0).child(grouped_form))
            .child(el().w(280.0).child(group_box)),
    )
}
