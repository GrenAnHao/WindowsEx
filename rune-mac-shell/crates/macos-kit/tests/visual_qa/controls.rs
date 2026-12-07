use macos_kit::controls::{
    ArrowDirection, BadgeStyle, ButtonRole, CheckState, ColorWellStyle, DividerStyle, KeycapStyle,
    MacArrowButton, MacBadge, MacButton, MacCheckbox, MacColorWell, MacComboBox, MacDial,
    MacDisclosureButton, MacDisclosureGroup, MacDivider, MacIconButton, MacImageWell, MacKeycap,
    MacPopUpButton, MacProgressBar, MacProgressRing, MacPullDownButton, MacRadioGroup,
    MacSearchField, MacSecureField, MacSegmentedControl, MacSlider, MacSpinner, MacStepper,
    MacSwitch, MacTag, MacTextField, MacToggleButton, ProgressBarSize, ProgressRingSize,
    SearchFieldStyle, SegmentedMode, SliderMode, StepperLayout, TagStyle,
};
use macos_kit::icons::MacIcon;
use macos_kit::theme::{ControlState, MacTheme};
use macos_kit::tokens::colors::{MacAccent, srgb_rgba};
use macos_kit::tokens::sizes::ControlSize;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use rune::{Color, Cx, El, Orientation, TextEdit, col, el, row, spacer, text};

fn qa_card(title: &str, theme: &MacTheme, body: El) -> El {
    let pal = theme.palette();
    let card_bg = if theme.dark {
        srgb_rgba(32, 35, 43, 0.96)
    } else {
        srgb_rgba(255, 255, 255, 0.98)
    };
    let card_border = if theme.dark {
        Color::WHITE.alpha(0.11)
    } else {
        Color::BLACK.alpha(0.08)
    };
    col()
        .w_full()
        .padding(14.0)
        .gap(10.0)
        .radius(14.0)
        .continuous_corners()
        .fill(card_bg)
        .border(theme.hairline_dip(), card_border)
        .child(
            text(title)
                .font(MacTypography::style(MacTextRole::Headline, false))
                .color(pal.label_primary),
        )
        .child(body)
}

#[derive(Clone)]
pub(super) struct ControlsShowcaseState {
    theme: MacTheme,
    text_filled: TextEdit,
    text_invalid: TextEdit,
    secret: TextEdit,
    search_dialog: TextEdit,
    search_toolbar: TextEdit,
    combo_closed: TextEdit,
    combo_open: TextEdit,
}

impl ControlsShowcaseState {
    pub(super) fn new(theme: MacTheme) -> Self {
        Self {
            theme,
            text_filled: TextEdit::new("Alice Appleseed"),
            text_invalid: TextEdit::new("Invalid path /?"),
            secret: TextEdit::new("hunter2-macos"),
            search_dialog: TextEdit::new("Liquid Glass"),
            search_toolbar: TextEdit::new("Spotlight"),
            combo_closed: TextEdit::new("Swift 6.2"),
            combo_open: TextEdit::new("Apple"),
        }
    }
}

pub(super) fn controls_matrix_view(state: &ControlsShowcaseState, _: &mut Cx<ControlsShowcaseState>) -> El {
    let theme = &state.theme;
    let over_glass = theme.over_glass();
    let pal = theme.palette();
    let mut overlay_layer = Vec::new();

    let bg_fill = if theme.dark {
        srgb_rgba(24, 26, 32, 1.0)
    } else {
        // Explicit warm-white `#F8F7F4` surface check per AGENTS.md visual gate.
        srgb_rgba(248, 247, 244, 1.0)
    };

    // Column 1: Buttons & Toggles.
    let buttons_card = qa_card(
        "Buttons (7 Roles · 5 Sizes · Toggle · Icon · Arrow)",
        theme,
        col()
            .w_full()
            .gap(8.0)
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(MacButton::new("Default").role(ButtonRole::Default).build(theme))
                    .child(MacButton::new("Prominent").role(ButtonRole::Prominent).build(theme))
                    .child(MacButton::new("Tinted").role(ButtonRole::Tinted).build(theme))
                    .child(MacButton::new("Destructive").role(ButtonRole::Destructive).build(theme)),
            )
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(
                        MacButton::new("Danger CTA")
                            .role(ButtonRole::ProminentDestructive)
                            .build(theme),
                    )
                    .child(MacButton::new("Borderless").role(ButtonRole::Borderless).build(theme))
                    .child(MacButton::new("Disabled").disabled(true).build(theme)),
            )
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(
                        MacButton::new("Mini")
                            .role(ButtonRole::Prominent)
                            .size(ControlSize::Mini)
                            .build(theme),
                    )
                    .child(
                        MacButton::new("Small")
                            .role(ButtonRole::Prominent)
                            .size(ControlSize::Small)
                            .build(theme),
                    )
                    .child(
                        MacButton::new("Medium")
                            .role(ButtonRole::Prominent)
                            .size(ControlSize::Medium)
                            .build(theme),
                    )
                    .child(
                        MacButton::new("Large")
                            .role(ButtonRole::Prominent)
                            .size(ControlSize::Large)
                            .build(theme),
                    )
                    .child(
                        MacButton::new("XL Pill")
                            .role(ButtonRole::Prominent)
                            .size(ControlSize::ExtraLarge)
                            .icon(&MacIcon::SPARKLES)
                            .build(theme),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(MacToggleButton::new("Pin Off", false).build(theme))
                    .child(MacToggleButton::new("Pinned", true).icon(&MacIcon::STAR).build(theme))
                    .child(MacIconButton::new(&MacIcon::PLUS).label("Add").build(theme))
                    .child(
                        MacIconButton::new(&MacIcon::HEART)
                            .circular(true)
                            .on(true)
                            .label("Fav")
                            .build(theme),
                    )
                    .child(MacArrowButton::new(ArrowDirection::Left).build(theme))
                    .child(MacArrowButton::new(ArrowDirection::Up).build(theme))
                    .child(MacArrowButton::new(ArrowDirection::Down).build(theme))
                    .child(MacArrowButton::new(ArrowDirection::Right).build(theme)),
            ),
    );

    let toggles_card = qa_card(
        "Switch (Off/On/MagnifyLens) · Checkbox · RadioGroup",
        theme,
        col()
            .w_full()
            .gap(10.0)
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .center_y()
                    .child(MacSwitch::new(false).size(ControlSize::Mini).label("Mini").build(theme))
                    .child(MacSwitch::new(true).size(ControlSize::Small).label("Small").build(theme))
                    .child(MacSwitch::new(true).label("On").build(theme))
                    .child(MacSwitch::new(false).label("Off").build(theme)),
            )
            .child(
                row()
                    .w_full()
                    .gap(14.0)
                    .center_y()
                    .child(
                        MacSwitch::new(true)
                            .size(ControlSize::Large)
                            .lens_active(true)
                            .state(ControlState::Pressed)
                            .label("Lens (Active)")
                            .build(theme),
                    )
                    .child(
                        MacSwitch::new(false)
                            .label("Disabled")
                            .disabled(true)
                            .build(theme),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .wrap()
                    .gap(12.0)
                    .center_y()
                    .child(MacCheckbox::new(CheckState::Unchecked).label("Unchecked").build(theme))
                    .child(MacCheckbox::new(CheckState::Checked).label("Checked").build(theme))
                    .child(MacCheckbox::new(CheckState::Mixed).label("Mixed").build(theme))
                    .child(
                        MacCheckbox::new(CheckState::Checked)
                            .label("Disabled")
                            .disabled(true)
                            .build(theme),
                    ),
            )
            .child(
                MacRadioGroup::new(&["Automatic", "Light", "Dark"], Some(2))
                    .label("Appearance")
                    .orientation(Orientation::Horizontal)
                    .build(theme),
            ),
    );

    // Column 2: Sliders, Dials, Segmented, Popups, Steppers.
    let sliders_card = qa_card(
        "Sliders (Continuous · Ticked · CenterBiased · MagnifyLens) & Dial",
        theme,
        row()
            .gap(16.0)
            .center_y()
            .child(
                col()
                    .grow(1.0)
                    .gap(8.0)
                    .child(
                        MacSlider::new("sl-cont", 64.0)
                            .range(0.0..=100.0)
                            .width(240.0)
                            .label("Brightness")
                            .build(theme),
                    )
                    .child(
                        MacSlider::new("sl-tick", 50.0)
                            .range(0.0..=100.0)
                            .mode(SliderMode::Ticked { count: 7 })
                            .width(240.0)
                            .label("Speed (7 ticks)")
                            .build(theme),
                    )
                    .child(
                        MacSlider::new("sl-center", -0.35)
                            .range(-1.0..=1.0)
                            .mode(SliderMode::CenterBiased)
                            .width(240.0)
                            .label("Balance")
                            .build(theme),
                    )
                    .child(
                        MacSlider::new("sl-drag", 72.0)
                            .range(0.0..=100.0)
                            .width(240.0)
                            .dragging(true)
                            .label("Active Drag MagnifyLens")
                            .build(theme),
                    ),
            )
            .child(
                col()
                    .gap(10.0)
                    .items_center()
                    .child(
                        MacDial::new("dial-c", 225.0)
                            .range(0.0..=360.0)
                            .tick_count(12)
                            .show_value(true)
                            .label("Rotation")
                            .build(theme),
                    ),
            ),
    );

    let seg_popup_card = qa_card(
        "Segmented · PopUp · PullDown · Stepper",
        theme,
        col()
            .gap(10.0)
            .child(
                row()
                    .gap(10.0)
                    .center_y()
                    .child(
                        MacSegmentedControl::new(&["List", "Grid", "Column"], Some(1))
                            .icon(0, &MacIcon::SLIDERS_HORIZONTAL)
                            .icon(1, &MacIcon::SPARKLES)
                            .width(240.0)
                            .build(theme),
                    )
                    .child(
                        MacSegmentedControl::new(&["Back", "Next"], None)
                            .mode(SegmentedMode::Action)
                            .size(ControlSize::Small)
                            .build(theme),
                    ),
            )
            .child(
                row()
                    .gap(10.0)
                    .center_y()
                    .child(MacPopUpButton::new("pu-fmt", &["PNG", "HEIC", "TIFF"], Some(0)).build(theme))
                    .child(MacPopUpButton::chevron_only("pu-chev", &["1x", "1.5x", "2x"], Some(1)).build(theme))
                    .child(
                        MacPullDownButton::new("pd-act", "Actions", &["Duplicate", "Share", "Delete"])
                            .icon(&MacIcon::GEAR)
                            .build(theme),
                    ),
            )
            .child(
                row()
                    .gap(12.0)
                    .center_y()
                    .child(MacStepper::new(4.0).layout(StepperLayout::NoField).build(theme))
                    .child(MacStepper::new(42.0).layout(StepperLayout::InsideField).build(theme))
                    .child(MacStepper::new(12.5).decimals(1).layout(StepperLayout::OutsideField).build(theme)),
            ),
    );

    // Column 3: Fields, Progress, Disclosure, Wells, Badges, and vivid OverGlass card.
    let combo_open = MacComboBox::new("cb-open", &state.combo_open, &["Apple", "Apricot", "Avocado"])
        .open(true)
        .width(Some(188.0))
        .build_with_layer(theme, &mut overlay_layer);

    let fields_card = qa_card(
        "Fields (Strict ContentArea · Text · Secure · Search · Combo)",
        theme,
        col()
            .gap(8.0)
            .child(
                row()
                    .gap(8.0)
                    .child(
                        MacTextField::new(&state.text_filled)
                            .width(Some(205.0))
                            .leading_icon(&MacIcon::DOC)
                            .clear_button(true)
                            .build(theme),
                    )
                    .child(
                        MacTextField::new(&state.text_invalid)
                            .width(Some(195.0))
                            .invalid(true)
                            .build(theme),
                    ),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(
                        MacSecureField::new(&state.secret)
                            .width(Some(195.0))
                            .revealed(false)
                            .build(theme),
                    )
                    .child(
                        MacSearchField::new(&state.search_dialog)
                            .field_style(SearchFieldStyle::DialogRoundedRect)
                            .width(Some(205.0))
                            .always_show_clear(true)
                            .build(theme),
                    ),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(
                        MacComboBox::new("cb-closed", &state.combo_closed, &["Swift 6.2", "Rust 1.85"])
                            .width(Some(205.0))
                            .build(theme),
                    )
                    .child(combo_open),
            )
            .child(spacer().h(94.0)),
    );

    let progress_well_card = qa_card(
        "Progress · Disclosure · Wells · Badges · Keycaps",
        theme,
        col()
            .gap(10.0)
            .child(
                row()
                    .gap(12.0)
                    .center_y()
                    .child(
                        MacProgressBar::new(Some(0.68))
                            .bar_size(ProgressBarSize::Medium)
                            .width(Some(140.0))
                            .show_percentage(true)
                            .build(theme),
                    )
                    .child(
                        MacProgressBar::new(None)
                            .bar_size(ProgressBarSize::Small)
                            .width(Some(96.0))
                            .build(theme),
                    )
                    .child(
                        MacProgressRing::new(Some(0.75))
                            .ring_size(ProgressRingSize::Small)
                            .build(theme),
                    )
                    .child(
                        MacProgressRing::new(Some(0.75))
                            .ring_size(ProgressRingSize::Large)
                            .build(theme),
                    )
                    .child(MacSpinner::new().build(theme)),
            )
            .child(MacDivider::horizontal().divider_style(DividerStyle::Hairline).build(theme))
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .items_start()
                    .child(MacDisclosureButton::new(false).label("Closed").build(theme))
                    .child(
                        col().w(170.0).child(
                            MacDisclosureGroup::new("Details", true)
                                .child(MacBadge::new("3 items").badge_style(BadgeStyle::Subtle).build(theme))
                                .build(theme),
                        ),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .center_y()
                    .child(
                        MacColorWell::new("cw-min", MacAccent::Blue.color(theme.dark, theme.high_contrast))
                            .well_style(ColorWellStyle::Minimal)
                            .build(theme),
                    )
                    .child(
                        MacColorWell::new("cw-exp", MacAccent::Pink.color(theme.dark, theme.high_contrast))
                            .well_style(ColorWellStyle::Expanded)
                            .build(theme),
                    )
                    .child(MacImageWell::new().icon(&MacIcon::SPARKLES).build(theme))
                    .child(MacImageWell::new().icon(&MacIcon::FOLDER).drop_targeted(true).build(theme)),
            )
            .child(
                row()
                    .wrap()
                    .gap(6.0)
                    .center_y()
                    .child(MacBadge::new("Neutral").badge_style(BadgeStyle::Neutral).build(theme))
                    .child(MacBadge::new("Accent").badge_style(BadgeStyle::Accent).build(theme))
                    .child(MacBadge::new("Success").badge_style(BadgeStyle::Success).build(theme))
                    .child(MacBadge::new("Warning").badge_style(BadgeStyle::Warning).build(theme))
                    .child(MacBadge::new("Destructive").badge_style(BadgeStyle::Destructive).build(theme))
                    .child(
                        MacTag::new("Glass")
                            .tag_style(TagStyle::Tinted(MacAccent::Cyan))
                            .dot(MacAccent::Cyan.color(theme.dark, theme.high_contrast))
                            .removable(true)
                            .build(theme),
                    )
                    .child(MacKeycap::new(&["⌘", "⇧", "K"]).keycap_style(KeycapStyle::Surface).build(theme)),
            ),
    );

    let overglass_panel = el()
        .w_full()
        .padding(14.0)
        .radius(14.0)
        .continuous_corners()
        .clip_rounded(14.0)
        .linear_gradient(
            1.6,
            if theme.dark {
                [
                    (0.0, srgb_rgba(14, 48, 92, 1.0)),
                    (0.55, srgb_rgba(78, 28, 96, 1.0)),
                    (1.0, srgb_rgba(16, 68, 74, 1.0)),
                ]
            } else {
                [
                    (0.0, srgb_rgba(102, 184, 255, 1.0)),
                    (0.55, srgb_rgba(248, 152, 206, 1.0)),
                    (1.0, srgb_rgba(128, 228, 192, 1.0)),
                ]
            },
        )
        .child(
            col()
                .gap(8.0)
                .child(
                    text("Over-Glass Surface Context & Glass Controls")
                        .font(MacTypography::style(MacTextRole::Headline, false))
                        .color(Color::WHITE),
                )
                .child(
                    row()
                        .wrap()
                        .gap(8.0)
                        .center_y()
                        .child(MacButton::new("Glass Action").role(ButtonRole::Glass).build(&over_glass))
                        .child(
                            MacIconButton::new(&MacIcon::BELL)
                                .role(ButtonRole::Glass)
                                .circular(true)
                                .label("Notify")
                                .build(&over_glass),
                        )
                        .child(
                            MacSearchField::new(&state.search_toolbar)
                                .field_style(SearchFieldStyle::ToolbarPill)
                                .width(Some(150.0))
                                .build(&over_glass),
                        )
                        .child(MacSwitch::new(true).build(&over_glass))
                        .child(MacBadge::new("OverGlass").badge_style(BadgeStyle::OverGlass).build(&over_glass)),
                )
                .child(
                    row()
                        .gap(12.0)
                        .center_y()
                        .child(MacSlider::new("sl-og", 58.0).width(165.0).build(&over_glass))
                        .child(
                            MacSegmentedControl::new(&["All", "Unread"], Some(0))
                                .width(136.0)
                                .build(&over_glass),
                        )
                        .child(MacDial::new("dial-og", 135.0).diameter(36.0).build(&over_glass)),
                ),
        );

    col()
        .w_full()
        .h_full()
        .fill(bg_fill)
        .padding(18.0)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text(if theme.dark {
                        "macOS 27 Rune UI Kit — Controls Matrix (Dark · 1.5x DPI)"
                    } else {
                        "macOS 27 Rune UI Kit — Controls Matrix (#F8F7F4 White · 1.5x DPI)"
                    })
                    .font(MacTypography::style(MacTextRole::Title2, false))
                    .color(pal.label_primary),
                )
                .child(
                    MacBadge::new("M2 · ContentArea + OverGlass")
                        .badge_style(BadgeStyle::Accent)
                        .build(theme),
                ),
        )
        .child(
            row()
                .w_full()
                .grow(1.0)
                .gap(12.0)
                .items_start()
                .child(col().w(445.0).gap(12.0).child(buttons_card).child(toggles_card))
                .child(col().w(475.0).gap(12.0).child(sliders_card).child(seg_popup_card).child(overglass_panel))
                .child(col().grow(1.0).gap(12.0).child(fields_card).child(progress_well_card)),
        )
        .children(overlay_layer)
}
