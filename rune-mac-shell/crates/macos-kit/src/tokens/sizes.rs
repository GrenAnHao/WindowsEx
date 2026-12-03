//! Official macOS 27.0.2 `Sizes` (65 variables across 5 `ControlSize` tiers) and exact
//! Window / Chrome / Container / Overlay geometry constants.

/// AppKit / macOS 27 `ControlSize` tiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ControlSize {
    Mini,
    Small,
    #[default]
    Medium,
    Large,
    ExtraLarge,
}

impl ControlSize {
    /// All 5 control sizes in ascending order.
    pub const ALL: [ControlSize; 5] = [
        Self::Mini,
        Self::Small,
        Self::Medium,
        Self::Large,
        Self::ExtraLarge,
    ];

    /// Zero-based index `[0..=4]`.
    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Mini => 0,
            Self::Small => 1,
            Self::Medium => 2,
            Self::Large => 3,
            Self::ExtraLarge => 4,
        }
    }

    /// Official Figma `Sizes` mode name.
    #[inline]
    pub const fn mode_name(self) -> &'static str {
        match self {
            Self::Mini => "Mini",
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::Large => "Large",
            Self::ExtraLarge => "XL",
        }
    }

    /// Short display label.
    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Mini => "Mini",
            Self::Small => "Small",
            Self::Medium => "Med",
            Self::Large => "Large",
            Self::ExtraLarge => "XL",
        }
    }

    /// Localized Chinese label.
    #[inline]
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Mini => "迷你",
            Self::Small => "小",
            Self::Medium => "中",
            Self::Large => "大",
            Self::ExtraLarge => "超大",
        }
    }
}

/// Five-tier control size lookup table indexed via [`BySize::for_size`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BySize<T> {
    pub mini: T,
    pub small: T,
    pub medium: T,
    pub large: T,
    pub extra_large: T,
}

impl<T: Copy> BySize<T> {
    /// Constructs a `BySize<T>` from `[Mini, Small, Medium, Large, ExtraLarge]`.
    #[inline]
    pub const fn new(mini: T, small: T, medium: T, large: T, extra_large: T) -> Self {
        Self {
            mini,
            small,
            medium,
            large,
            extra_large,
        }
    }

    /// Returns the value matching `size`.
    #[inline]
    pub const fn for_size(self, size: ControlSize) -> T {
        match size {
            ControlSize::Mini => self.mini,
            ControlSize::Small => self.small,
            ControlSize::Medium => self.medium,
            ControlSize::Large => self.large,
            ControlSize::ExtraLarge => self.extra_large,
        }
    }
}

/// Total number of official `Sizes` variables defined in macOS 27.0.2.
pub const MAC_SIZE_TOKEN_COUNT: usize = 65;

/// Full capsule corner radius literal used by macOS 27 for Large/XL buttons, Disclosure, and Switches.
pub const CAPSULE_RADIUS_DIP: f32 = 1000.0;

// ---------------------------------------------------------------------------
// All 64 Numeric `Sizes` Variables (+ `Mode` string = 65 official variables)
// ---------------------------------------------------------------------------

pub const GLOBAL_HEIGHT: BySize<f32> = BySize::new(16.0, 20.0, 24.0, 28.0, 36.0);
pub const GLOBAL_RADIUS: BySize<f32> = BySize::new(4.0, 5.0, 6.0, 7.0, 9.0);
pub const GLOBAL_FONT_SIZE: BySize<f32> = BySize::new(10.0, 11.0, 13.0, 13.0, 13.0);

pub const BUTTON_PADDING_X: BySize<f32> = BySize::new(7.0, 10.0, 16.0, 16.0, 16.0);
pub const BUTTON_RADIUS: BySize<f32> = BySize::new(4.0, 5.0, 6.0, 1000.0, 1000.0);
pub const ARROW_BUTTON_FONT_SIZE: BySize<f32> = BySize::new(11.0, 13.0, 13.0, 13.0, 13.0);

pub const SWITCH_TRACK_WIDTH: BySize<f32> = BySize::new(36.0, 44.0, 54.0, 64.0, 80.0);
pub const SWITCH_TRACK_HEIGHT: BySize<f32> = GLOBAL_HEIGHT;
pub const SWITCH_KNOB_WIDTH: BySize<f32> = BySize::new(21.0, 26.0, 32.0, 38.0, 47.0);
pub const SWITCH_KNOB_HEIGHT: BySize<f32> = BySize::new(13.0, 16.0, 20.0, 24.0, 30.0);
pub const SWITCH_KNOB_CLICKED_WIDTH: BySize<f32> = BySize::new(33.0, 40.0, 50.0, 59.0, 73.0);
pub const SWITCH_KNOB_CLICKED_HEIGHT: BySize<f32> = BySize::new(20.0, 26.0, 31.0, 37.0, 46.0);

pub const SLIDER_KNOB_WIDTH: BySize<f32> = BySize::new(16.0, 18.0, 20.0, 24.0, 24.0);
pub const SLIDER_KNOB_HEIGHT: BySize<f32> = BySize::new(12.0, 14.0, 16.0, 20.0, 20.0);
pub const SLIDER_KNOB_CLICKED_WIDTH: BySize<f32> = BySize::new(20.0, 23.0, 25.0, 30.0, 30.0);
pub const SLIDER_KNOB_CLICKED_HEIGHT: BySize<f32> = BySize::new(15.0, 18.0, 20.0, 25.0, 25.0);
pub const SLIDER_KNOB_INSET: BySize<f32> = BySize::new(2.0, 1.0, 0.0, -2.0, -2.0);
pub const SLIDER_TICKED_KNOB_WIDTH: BySize<f32> = BySize::new(8.0, 10.0, 20.0, 24.0, 24.0);
pub const SLIDER_TICKED_KNOB_HEIGHT: BySize<f32> = BySize::new(16.0, 18.0, 16.0, 20.0, 20.0);
pub const SLIDER_TICKED_KNOB_CLICKED_WIDTH: BySize<f32> = BySize::new(10.0, 13.0, 25.0, 30.0, 30.0);
pub const SLIDER_TICKED_KNOB_CLICKED_HEIGHT: BySize<f32> = BySize::new(20.0, 23.0, 20.0, 25.0, 25.0);
pub const SLIDER_TRACK_INSET_X: BySize<f32> = BySize::new(1.0, 1.0, 1.0, 0.0, 0.0);
pub const SLIDER_TRACK_INSET_Y: BySize<f32> = BySize::new(1.0, 1.0, 1.0, 0.0, 0.0);
pub const SLIDER_TRACK_TICK_SPACING: BySize<f32> = BySize::new(2.0, 2.0, 2.0, 3.0, 3.0);

pub const DIAL_KNOB_HEIGHT: BySize<f32> = BySize::new(4.0, 5.0, 6.0, 6.0, 7.0);
pub const DIAL_KNOB_INSET: BySize<f32> = BySize::new(2.0, 2.5, 3.0, 3.0, 3.0);

pub const CHECKBOX_WIDTH: BySize<f32> = BySize::new(12.0, 14.0, 16.0, 18.0, 18.0);
pub const CHECKBOX_RADIUS: BySize<f32> = BySize::new(3.5, 4.5, 5.5, 6.5, 6.5);
pub const CHECKBOX_CHECKMARK_WIDTH: BySize<f32> = BySize::new(7.78, 9.31, 9.31, 11.72, 11.72);
pub const CHECKBOX_CHECKMARK_HEIGHT: BySize<f32> = BySize::new(7.55, 8.93, 8.93, 11.3, 11.3);

pub const RADIO_WIDTH: BySize<f32> = BySize::new(12.0, 14.0, 16.0, 18.0, 18.0);
pub const RADIO_DOT_WIDTH: BySize<f32> = BySize::new(4.0, 4.8, 4.8, 5.0, 5.0);
pub const RADIO_DASH_WIDTH: BySize<f32> = BySize::new(5.5, 6.5, 6.5, 8.0, 8.0);
pub const RADIO_DASH_HEIGHT: BySize<f32> = BySize::new(1.7, 2.0, 2.0, 2.0, 2.0);
pub const RADIO_SPACING: BySize<f32> = BySize::new(3.0, 3.0, 3.0, 5.0, 7.0);

pub const SEGMENTED_MARGINS: BySize<f32> = BySize::new(6.0, 8.0, 10.0, 12.0, 14.0);
pub const SEGMENTED_SEPARATOR_HEIGHT: BySize<f32> = BySize::new(10.0, 12.0, 14.0, 18.0, 20.0);

pub const FIELDS_INSET_LEFT: BySize<f32> = BySize::new(6.0, 6.0, 8.0, 8.0, 10.0);
pub const FIELDS_INSET_RIGHT: BySize<f32> = BySize::new(6.0, 6.0, 8.0, 8.0, 10.0);
pub const FIELDS_SEARCH_GLYPH_FONT_SIZE: BySize<f32> = BySize::new(11.0, 13.0, 13.0, 13.0, 13.0);
pub const FIELDS_SEARCH_GLYPH_LEADING: BySize<f32> = BySize::new(13.0, 15.0, 15.0, 15.0, 15.0);
pub const CURSOR_HEIGHT: BySize<f32> = BySize::new(14.0, 16.0, 18.0, 18.0, 18.0);

pub const COMBO_BUTTON_WIDTH: BySize<f32> = BySize::new(16.0, 20.0, 24.0, 24.0, 30.0);
pub const COMBO_BUTTON_INSET: BySize<f32> = BySize::new(2.0, 2.0, 2.0, 2.0, 3.0);
pub const COMBO_BUTTON_RADIUS: BySize<f32> = BySize::new(2.5, 3.5, 4.5, 5.5, 6.5);
pub const COMBO_TEXT_INSET_RIGHT: BySize<f32> = BySize::new(20.0, 24.0, 28.0, 28.0, 34.0);
pub const COMBO_CHEVRON_FONT_SIZE: BySize<f32> = BySize::new(9.0, 10.0, 11.0, 12.5, 13.0);

pub const POPUP_INSET_LEFT: BySize<f32> = BySize::new(7.0, 10.0, 12.0, 14.0, 18.0);
pub const POPUP_CHEVRON_FONT_SIZE: BySize<f32> = BySize::new(10.0, 11.0, 11.0, 13.0, 13.0);

pub const DISCLOSURE_RADIUS: BySize<f32> = BySize::new(4.0, 5.0, 6.0, 1000.0, 1000.0);
pub const DISCLOSURE_FONT_SIZE: BySize<f32> = BySize::new(10.0, 10.0, 13.0, 13.0, 13.0);

pub const STEPPER_WIDTH: BySize<f32> = BySize::new(13.0, 17.0, 20.0, 23.0, 30.0);
pub const STEPPER_RADIUS: BySize<f32> = BySize::new(4.0, 5.0, 6.0, 7.0, 9.0);
pub const STEPPER_SEPARATOR_WIDTH: BySize<f32> = BySize::new(9.0, 11.0, 14.0, 15.0, 20.0);
pub const STEPPER_FONT_SIZE: BySize<f32> = BySize::new(8.0, 9.0, 12.0, 12.0, 12.0);

pub const COLOR_WELL_WIDTH: BySize<f32> = BySize::new(32.0, 40.0, 48.0, 56.0, 72.0);
pub const COLOR_WELL_HEIGHT: BySize<f32> = BySize::new(16.0, 20.0, 24.0, 28.0, 36.0);

pub const MENU_HEIGHT: BySize<f32> = BySize::new(19.0, 22.0, 24.0, 24.0, 24.0);
pub const MENU_FONT_SIZE: BySize<f32> = BySize::new(10.0, 11.0, 13.0, 13.0, 13.0);
pub const MENU_SYMBOL_FONT_SIZE: BySize<f32> = BySize::new(11.0, 11.0, 13.0, 13.0, 13.0);
pub const MENU_SYMBOL_WIDTH: BySize<f32> = BySize::new(6.0, 10.0, 12.0, 12.0, 12.0);
pub const MENU_HEADER_INSET_TOP: BySize<f32> = BySize::new(3.0, 4.0, 5.0, 5.0, 5.0);
pub const MENU_HEADER_INSET_BOTTOM: BySize<f32> = BySize::new(2.0, 3.0, 4.0, 4.0, 4.0);
pub const MENU_HEADER_INSET_LEFT: BySize<f32> = BySize::new(14.0, 18.0, 20.0, 20.0, 20.0);

/// Named `Sizes` table entry for documentation, diagnostics, and unit assertions.
#[derive(Clone, Copy, Debug)]
pub struct MacSizeEntry {
    pub name: &'static str,
    pub values: BySize<f32>,
}

/// Complete catalog of all 64 numeric `Sizes` variables (+ `Mode` = 65 total variables).
pub const MAC_SIZE_ENTRIES: &[MacSizeEntry] = &[
    MacSizeEntry { name: "Arrow Button/Font Size", values: ARROW_BUTTON_FONT_SIZE },
    MacSizeEntry { name: "Button/Padding - Horizontal", values: BUTTON_PADDING_X },
    MacSizeEntry { name: "Button/Radius", values: BUTTON_RADIUS },
    MacSizeEntry { name: "Checkboxes/Height - Checkmark", values: CHECKBOX_CHECKMARK_HEIGHT },
    MacSizeEntry { name: "Checkboxes/Radius", values: CHECKBOX_RADIUS },
    MacSizeEntry { name: "Checkboxes/Width", values: CHECKBOX_WIDTH },
    MacSizeEntry { name: "Checkboxes/Width - Checkmark", values: CHECKBOX_CHECKMARK_WIDTH },
    MacSizeEntry { name: "Color Well/Height", values: COLOR_WELL_HEIGHT },
    MacSizeEntry { name: "Color Well/Width", values: COLOR_WELL_WIDTH },
    MacSizeEntry { name: "Combo Button/Font Size - Chevron", values: COMBO_CHEVRON_FONT_SIZE },
    MacSizeEntry { name: "Combo Button/Inset", values: COMBO_BUTTON_INSET },
    MacSizeEntry { name: "Combo Button/Radius - Button", values: COMBO_BUTTON_RADIUS },
    MacSizeEntry { name: "Combo Button/Text - Inset - Right", values: COMBO_TEXT_INSET_RIGHT },
    MacSizeEntry { name: "Combo Button/Width - Button", values: COMBO_BUTTON_WIDTH },
    MacSizeEntry { name: "Cursor/Height", values: CURSOR_HEIGHT },
    MacSizeEntry { name: "Dial/Height - Knob", values: DIAL_KNOB_HEIGHT },
    MacSizeEntry { name: "Dial/Inset - Knob", values: DIAL_KNOB_INSET },
    MacSizeEntry { name: "Disclosure/Font Size", values: DISCLOSURE_FONT_SIZE },
    MacSizeEntry { name: "Disclosure/Radius", values: DISCLOSURE_RADIUS },
    MacSizeEntry { name: "Fields/Font Size - Search Glyph", values: FIELDS_SEARCH_GLYPH_FONT_SIZE },
    MacSizeEntry { name: "Fields/Inset - Left", values: FIELDS_INSET_LEFT },
    MacSizeEntry { name: "Fields/Inset - Right", values: FIELDS_INSET_RIGHT },
    MacSizeEntry { name: "Fields/Leading - Search Glyph", values: FIELDS_SEARCH_GLYPH_LEADING },
    MacSizeEntry { name: "Global/Font Size", values: GLOBAL_FONT_SIZE },
    MacSizeEntry { name: "Global/Height", values: GLOBAL_HEIGHT },
    MacSizeEntry { name: "Global/Radius", values: GLOBAL_RADIUS },
    MacSizeEntry { name: "Menu/Font Size", values: MENU_FONT_SIZE },
    MacSizeEntry { name: "Menu/Font Size - Symbol", values: MENU_SYMBOL_FONT_SIZE },
    MacSizeEntry { name: "Menu/Height", values: MENU_HEIGHT },
    MacSizeEntry { name: "Menu/Inset - Bottom - Header", values: MENU_HEADER_INSET_BOTTOM },
    MacSizeEntry { name: "Menu/Inset - Left - Header", values: MENU_HEADER_INSET_LEFT },
    MacSizeEntry { name: "Menu/Inset - Top - Header", values: MENU_HEADER_INSET_TOP },
    MacSizeEntry { name: "Menu/Width - Symbol", values: MENU_SYMBOL_WIDTH },
    MacSizeEntry { name: "Popup/Font Size - Chevron", values: POPUP_CHEVRON_FONT_SIZE },
    MacSizeEntry { name: "Popup/Inset - Left", values: POPUP_INSET_LEFT },
    MacSizeEntry { name: "Radio Button/Height - Dash", values: RADIO_DASH_HEIGHT },
    MacSizeEntry { name: "Radio Button/Spacing", values: RADIO_SPACING },
    MacSizeEntry { name: "Radio Button/Width", values: RADIO_WIDTH },
    MacSizeEntry { name: "Radio Button/Width - Dash", values: RADIO_DASH_WIDTH },
    MacSizeEntry { name: "Radio Button/Width - Dot", values: RADIO_DOT_WIDTH },
    MacSizeEntry { name: "Segmented Control/Height - Separator", values: SEGMENTED_SEPARATOR_HEIGHT },
    MacSizeEntry { name: "Segmented Control/Margins", values: SEGMENTED_MARGINS },
    MacSizeEntry { name: "Slider/Knob - Non-ticked Slider/Height", values: SLIDER_KNOB_HEIGHT },
    MacSizeEntry { name: "Slider/Knob - Non-ticked Slider/Height - Clicked", values: SLIDER_KNOB_CLICKED_HEIGHT },
    MacSizeEntry { name: "Slider/Knob - Non-ticked Slider/Inset", values: SLIDER_KNOB_INSET },
    MacSizeEntry { name: "Slider/Knob - Non-ticked Slider/Width", values: SLIDER_KNOB_WIDTH },
    MacSizeEntry { name: "Slider/Knob - Non-ticked Slider/Width - Clicked", values: SLIDER_KNOB_CLICKED_WIDTH },
    MacSizeEntry { name: "Slider/Knob - Ticked Slider/Height", values: SLIDER_TICKED_KNOB_HEIGHT },
    MacSizeEntry { name: "Slider/Knob - Ticked Slider/Height - Clicked", values: SLIDER_TICKED_KNOB_CLICKED_HEIGHT },
    MacSizeEntry { name: "Slider/Knob - Ticked Slider/Width", values: SLIDER_TICKED_KNOB_WIDTH },
    MacSizeEntry { name: "Slider/Knob - Ticked Slider/Width - Clicked", values: SLIDER_TICKED_KNOB_CLICKED_WIDTH },
    MacSizeEntry { name: "Slider/Track/Inset - Horizontal", values: SLIDER_TRACK_INSET_X },
    MacSizeEntry { name: "Slider/Track/Inset - Vertical", values: SLIDER_TRACK_INSET_Y },
    MacSizeEntry { name: "Slider/Track/Tick Spacing", values: SLIDER_TRACK_TICK_SPACING },
    MacSizeEntry { name: "Stepper/Font Size", values: STEPPER_FONT_SIZE },
    MacSizeEntry { name: "Stepper/Radius", values: STEPPER_RADIUS },
    MacSizeEntry { name: "Stepper/Width", values: STEPPER_WIDTH },
    MacSizeEntry { name: "Stepper/Width - Separator", values: STEPPER_SEPARATOR_WIDTH },
    MacSizeEntry { name: "Toggle (Switch)/Knob - Clicked - Height", values: SWITCH_KNOB_CLICKED_HEIGHT },
    MacSizeEntry { name: "Toggle (Switch)/Knob - Clicked - Width", values: SWITCH_KNOB_CLICKED_WIDTH },
    MacSizeEntry { name: "Toggle (Switch)/Knob - Height", values: SWITCH_KNOB_HEIGHT },
    MacSizeEntry { name: "Toggle (Switch)/Knob - Width", values: SWITCH_KNOB_WIDTH },
    MacSizeEntry { name: "Toggle (Switch)/Track - Height", values: SWITCH_TRACK_HEIGHT },
    MacSizeEntry { name: "Toggle (Switch)/Track - Width", values: SWITCH_TRACK_WIDTH },
];

// ---------------------------------------------------------------------------
// Per-Control Bundled Metrics Helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonSizeMetrics {
    pub height: f32,
    pub radius: f32,
    pub padding_x: f32,
    pub font_size: f32,
    pub arrow_font_size: f32,
}

impl ButtonSizeMetrics {
    pub const fn for_size(size: ControlSize) -> Self {
        Self {
            height: GLOBAL_HEIGHT.for_size(size),
            radius: BUTTON_RADIUS.for_size(size),
            padding_x: BUTTON_PADDING_X.for_size(size),
            font_size: GLOBAL_FONT_SIZE.for_size(size),
            arrow_font_size: ARROW_BUTTON_FONT_SIZE.for_size(size),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwitchSizeMetrics {
    pub track_width: f32,
    pub track_height: f32,
    pub knob_width: f32,
    pub knob_height: f32,
    pub knob_clicked_width: f32,
    pub knob_clicked_height: f32,
}

impl SwitchSizeMetrics {
    pub const fn for_size(size: ControlSize) -> Self {
        Self {
            track_width: SWITCH_TRACK_WIDTH.for_size(size),
            track_height: SWITCH_TRACK_HEIGHT.for_size(size),
            knob_width: SWITCH_KNOB_WIDTH.for_size(size),
            knob_height: SWITCH_KNOB_HEIGHT.for_size(size),
            knob_clicked_width: SWITCH_KNOB_CLICKED_WIDTH.for_size(size),
            knob_clicked_height: SWITCH_KNOB_CLICKED_HEIGHT.for_size(size),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderSizeMetrics {
    pub knob_width: f32,
    pub knob_height: f32,
    pub knob_clicked_width: f32,
    pub knob_clicked_height: f32,
    pub knob_inset: f32,
    pub ticked_width: f32,
    pub ticked_height: f32,
    pub ticked_clicked_width: f32,
    pub ticked_clicked_height: f32,
    pub track_inset_x: f32,
    pub track_inset_y: f32,
    pub tick_spacing: f32,
}

impl SliderSizeMetrics {
    pub const fn for_size(size: ControlSize) -> Self {
        Self {
            knob_width: SLIDER_KNOB_WIDTH.for_size(size),
            knob_height: SLIDER_KNOB_HEIGHT.for_size(size),
            knob_clicked_width: SLIDER_KNOB_CLICKED_WIDTH.for_size(size),
            knob_clicked_height: SLIDER_KNOB_CLICKED_HEIGHT.for_size(size),
            knob_inset: SLIDER_KNOB_INSET.for_size(size),
            ticked_width: SLIDER_TICKED_KNOB_WIDTH.for_size(size),
            ticked_height: SLIDER_TICKED_KNOB_HEIGHT.for_size(size),
            ticked_clicked_width: SLIDER_TICKED_KNOB_CLICKED_WIDTH.for_size(size),
            ticked_clicked_height: SLIDER_TICKED_KNOB_CLICKED_HEIGHT.for_size(size),
            track_inset_x: SLIDER_TRACK_INSET_X.for_size(size),
            track_inset_y: SLIDER_TRACK_INSET_Y.for_size(size),
            tick_spacing: SLIDER_TRACK_TICK_SPACING.for_size(size),
        }
    }
}

// ---------------------------------------------------------------------------
// macOS 27.0.2 Windows, Chrome, Containers & Overlays Official Geometry
// ---------------------------------------------------------------------------

// Windows & Traffic Lights
pub const WINDOW_CORNER_RADIUS_DIP: f32 = 16.0;
pub const UTILITY_PANEL_CORNER_RADIUS_DIP: f32 = 15.0;
pub const TRAFFIC_LIGHTS_STANDARD_W_DIP: f32 = 68.0;
pub const TRAFFIC_LIGHTS_STANDARD_H_DIP: f32 = 14.0;
pub const TRAFFIC_LIGHTS_STANDARD_GAP_DIP: f32 = 9.0;
pub const TRAFFIC_LIGHTS_UTILITY_W_DIP: f32 = 44.0;
pub const TRAFFIC_LIGHTS_UTILITY_H_DIP: f32 = 10.0;
pub const TRAFFIC_LIGHTS_UTILITY_GAP_DIP: f32 = 7.0;
pub const WINDOW_TITLEBAR_DEFAULT_H_DIP: f32 = 31.0;
pub const WINDOW_TITLEBAR_NO_TITLE_H_DIP: f32 = 30.0;
pub const WINDOW_TOOLBAR_UNIFIED_COMPACT_H_DIP: f32 = 40.0;
pub const WINDOW_TOOLBAR_UNIFIED_COMPACT_SIDEBAR_H_DIP: f32 = 46.0;
pub const WINDOW_TOOLBAR_UNIFIED_H_DIP: f32 = 52.0;
pub const WINDOW_TOOLBAR_EXPANDED_TITLE_H_DIP: f32 = 31.0;
pub const WINDOW_TOOLBAR_EXPANDED_BAR_H_DIP: f32 = 44.0;
pub const UTILITY_PANEL_TITLE_H_DIP: f32 = 16.0;
pub const UTILITY_TAB_BAR_W_DIP: f32 = 220.0;
pub const UTILITY_TAB_BAR_H_DIP: f32 = 30.0;
pub const UTILITY_TAB_ITEM_W_DIP: f32 = 44.0;
pub const UTILITY_TAB_ITEM_H_DIP: f32 = 30.0;
/// Selected `Utility Panel Tab Bar` Liquid Glass capsule radius (`4358:16980`, `r = 9.0pt`).
pub const UTILITY_TAB_ITEM_RADIUS_DIP: f32 = 9.0;

// Toolbar Items — Medium (`24.0pt` tall, `pad = 2.0pt`) & XL (`36.0pt` tall, `pad = 4.0pt`)
pub const TOOLBAR_BUTTON_SIZE_DIP: f32 = 24.0;
pub const TOOLBAR_BUTTON_GROUP_W_DIP: f32 = 72.0;
pub const TOOLBAR_POPUP_W_DIP: f32 = 57.0;
pub const TOOLBAR_PULLDOWN_W_DIP: f32 = 39.0;
pub const TOOLBAR_SEGMENTED_W_DIP: f32 = 121.0;
pub const TOOLBAR_SEARCH_W_DIP: f32 = 130.0;
pub const TOOLBAR_BUTTON_SIZE_XL_DIP: f32 = 36.0;
pub const TOOLBAR_BUTTON_GROUP_W_XL_DIP: f32 = 100.0;
pub const TOOLBAR_POPUP_W_XL_DIP: f32 = 63.0;
pub const TOOLBAR_PULLDOWN_W_XL_DIP: f32 = 50.0;
pub const TOOLBAR_SEGMENTED_W_XL_DIP: f32 = 145.0;
pub const TOOLBAR_SEARCH_W_XL_DIP: f32 = 130.0;

// Sidebars (dual-state Section Header heights: First Section vs Subsequent Sections)
pub const SIDEBAR_WIDTH_DIP: f32 = 240.0;
pub const SIDEBAR_ROW_SMALL_H_DIP: f32 = 24.0;
pub const SIDEBAR_ROW_SMALL_RADIUS_DIP: f32 = 5.0;
pub const SIDEBAR_ROW_MEDIUM_H_DIP: f32 = 32.0;
pub const SIDEBAR_ROW_MEDIUM_RADIUS_DIP: f32 = 5.0;
pub const SIDEBAR_ROW_LARGE_H_DIP: f32 = 36.0;
pub const SIDEBAR_ROW_LARGE_RADIUS_DIP: f32 = 8.0;
pub const SIDEBAR_GROUP_HEADER_SMALL_H_DIP: f32 = 19.0;
pub const SIDEBAR_GROUP_HEADER_SMALL_SUBSEQUENT_H_DIP: f32 = 34.0;
pub const SIDEBAR_GROUP_HEADER_MEDIUM_H_DIP: f32 = 22.0;
pub const SIDEBAR_GROUP_HEADER_MEDIUM_SUBSEQUENT_H_DIP: f32 = 39.0;
pub const SIDEBAR_GROUP_HEADER_LARGE_H_DIP: f32 = 25.0;
pub const SIDEBAR_GROUP_HEADER_LARGE_SUBSEQUENT_H_DIP: f32 = 43.0;

// Alerts (`494:3080` / `4311:12662`: Liquid Glass Medium/Large `r = 34.0pt`, Side-by-side `32pt`, Stacked `28pt`)
pub const ALERT_WIDTH_DIP: f32 = 260.0;
pub const ALERT_CORNER_RADIUS_DIP: f32 = 34.0;
pub const ALERT_PAD_LEFT_DIP: f32 = 16.0;
pub const ALERT_PAD_TOP_DIP: f32 = 20.0;
pub const ALERT_PAD_RIGHT_DIP: f32 = 16.0;
pub const ALERT_PAD_BOTTOM_DIP: f32 = 16.0;
pub const ALERT_GAP_DIP: f32 = 14.0;
/// Official `Type=Side-by-side` (`121:11240` -> `493:2934`) Alert action pill height (`32.0pt`).
pub const ALERT_BUTTON_SIDE_BY_SIDE_H_DIP: f32 = 32.0;
/// Official `Type=Stacked` (`121:11254` -> `493:2993`) Alert action pill height (`28.0pt`).
pub const ALERT_BUTTON_STACKED_H_DIP: f32 = 28.0;
/// Temporary compatibility alias until Wave 4/5 updates all Alert callers.
pub const ALERT_BUTTON_H_DIP: f32 = ALERT_BUTTON_STACKED_H_DIP;
pub const ALERT_BUTTON_RADIUS_DIP: f32 = 100.0;
pub const ALERT_SIDE_BY_SIDE_H_DIP: f32 = 152.0;
pub const ALERT_STACKED_H_DIP: f32 = 216.0;

// Sheets & Save Dialogs (`4358:15435`: full-bleed `0.0pt` root & `Content View` padding)
pub const SHEET_CORNER_RADIUS_DIP: f32 = 16.0;
pub const SHEET_PADDING_DIP: f32 = 0.0;
pub const SAVE_DIALOG_SMALL_W_DIP: f32 = 390.0;
pub const SAVE_DIALOG_SMALL_H_DIP: f32 = 318.0;
pub const SAVE_DIALOG_LARGE_W_DIP: f32 = 1000.0;
pub const SAVE_DIALOG_LARGE_H_DIP: f32 = 448.0;
pub const SAVE_DIALOG_CORNER_RADIUS_DIP: f32 = 16.0;

// Popovers & Menus (`4353:2522` `r = 12.0`, `685:23679` item `r = 8.0`, `4353:3151` separator `11.0pt`)
pub const POPOVER_CORNER_RADIUS_DIP: f32 = 20.0;
pub const POPOVER_PADDING_DIP: f32 = 20.0;
pub const POPOVER_GAP_DIP: f32 = 8.0;
pub const MENU_CORNER_RADIUS_DIP: f32 = 12.0;
pub const MENU_PAD_X_DIP: f32 = 12.0;
pub const MENU_PAD_Y_DIP: f32 = 5.0;
pub const MENU_ITEM_RADIUS_DIP: f32 = 8.0;
pub const MENU_SEPARATOR_SLOT_H_DIP: f32 = 11.0;

// Notifications & Tooltips (`0:2793` Tooltip `cornerRadius = 0.0`)
pub const NOTIFICATION_W_DIP: f32 = 344.0;
pub const NOTIFICATION_H_DIP: f32 = 77.0;
pub const NOTIFICATION_CORNER_RADIUS_DIP: f32 = 20.0;
pub const NOTIFICATION_PAD_LEFT_DIP: f32 = 10.0;
pub const NOTIFICATION_PAD_TOP_DIP: f32 = 12.0;
pub const NOTIFICATION_PAD_RIGHT_DIP: f32 = 14.0;
pub const NOTIFICATION_PAD_BOTTOM_DIP: f32 = 12.0;
pub const NOTIFICATION_GAP_DIP: f32 = 8.0;
pub const TOOLTIP_HEIGHT_DIP: f32 = 18.0;
pub const TOOLTIP_CORNER_RADIUS_DIP: f32 = 0.0;
pub const TOOLTIP_PAD_LEFT_DIP: f32 = 6.0;
pub const TOOLTIP_PAD_TOP_DIP: f32 = 3.0;
pub const TOOLTIP_PAD_RIGHT_DIP: f32 = 6.0;
pub const TOOLTIP_PAD_BOTTOM_DIP: f32 = 2.0;

// Forms & Group Boxes
pub const FORM_CORNER_RADIUS_DIP: f32 = 12.0;
pub const GROUP_BOX_CORNER_RADIUS_DIP: f32 = 12.0;
pub const FORM_BADGE_SM_DIP: f32 = 20.0;
pub const FORM_BADGE_LG_DIP: f32 = 26.0;
pub const FORM_BADGE_RADIUS_DIP: f32 = 5.0;

// Lists, Tables & Outline (`4356:13469` total header `28.0pt` wrapping `19.0pt` inner `_Column Headers`)
pub const TABLE_HEADER_H_DIP: f32 = 28.0;
pub const TABLE_HEADER_INNER_H_DIP: f32 = 19.0;
pub const TABLE_ROW_H_DIP: f32 = 20.0;
pub const TABLE_SELECTION_RADIUS_DIP: f32 = 8.0;
pub const OUTLINE_DISCLOSURE_W_DIP: f32 = 24.0;
pub const OUTLINE_DISCLOSURE_H_DIP: f32 = 14.0;

// Steppers, Wells, Progress & Scrollbar
pub const STEPPER_NO_FIELD_W_DIP: f32 = 20.0;
pub const STEPPER_INSIDE_FIELD_W_DIP: f32 = 62.0;
pub const STEPPER_OUTSIDE_FIELD_W_DIP: f32 = 66.0;
pub const STEPPER_DEFAULT_H_DIP: f32 = 24.0;
pub const IMAGE_WELL_SIZE_DIP: f32 = 30.0;
pub const IMAGE_WELL_RADIUS_DIP: f32 = 3.0;
pub const PROGRESS_BAR_SMALL_H_DIP: f32 = 6.0;
pub const PROGRESS_BAR_MEDIUM_H_DIP: f32 = 10.0;
pub const PROGRESS_RING_SMALL_DIP: f32 = 16.0;
pub const PROGRESS_RING_LARGE_DIP: f32 = 32.0;
pub const SPINNER_SIZE_DIP: f32 = 16.0;
pub const SCROLLBAR_TRACK_WIDTH_DIP: f32 = 12.0;
pub const SCROLLBAR_INSET_DIP: f32 = 3.0;
pub const SCROLLBAR_THUMB_REST_WIDTH_DIP: f32 = 6.0;

// MenuBar & Dock (macOS 27.0.2 Shell & `55pt` Official UI Kit Preview Mode)
pub const MENUBAR_SHELL_HEIGHT_DIP: f32 = 28.0;
pub const MENUBAR_REF_HEIGHT_DIP: f32 = 45.0;
pub const MENUBAR_ITEM_H_DIP: f32 = 24.0;
/// Logical item container corner radius (`_Menu Bar/*` frame `r = 4.0pt`).
pub const MENUBAR_ITEM_RADIUS_DIP: f32 = 4.0;
/// Visible Tahoe MenuBar `Selection` capsule corner radius (`552:10835..10847`, `r = 100.0pt`).
pub const MENUBAR_SELECTION_CAPSULE_RADIUS_DIP: f32 = 100.0;
/// Visible Tahoe MenuBar `Selection` capsule height (`552:10835..10847`, `h = 25.0pt`).
pub const MENUBAR_SELECTION_CAPSULE_H_DIP: f32 = 25.0;
pub const DOCK_HEIGHT_DIP: f32 = 55.0;
pub const DOCK_SLOT_W_DIP: f32 = 36.0;
pub const DOCK_SLOT_H_DIP: f32 = 47.0;
pub const DOCK_DOT_SIZE_DIP: f32 = 4.0;
/// Official `55pt` UI Kit Dock background corner radius (`4355:11465`, `r = 15.0pt`, `sm = 0.6`).
pub const DOCK_CORNER_RADIUS_DIP: f32 = 15.0;
/// Official `55pt` UI Kit Dock icon gap (`4355:8233`, `9.0pt`).
pub const DOCK_GAP_DIP: f32 = 9.0;
/// Official `55pt` UI Kit Dock horizontal & top padding (`4355:8233`, `8.0pt`).
pub const DOCK_PAD_X_DIP: f32 = 8.0;
pub const DOCK_PAD_TOP_DIP: f32 = 8.0;
/// Official `55pt` UI Kit Dock bottom screen clearance (`1512×993` template, `4.0pt`).
pub const DOCK_BOTTOM_MARGIN_DIP: f32 = 4.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_catalog_has_all_65_variables_and_finite_positive_bounds() {
        // 64 numeric tokens + 1 `Mode` string = 65 official `Sizes` variables.
        assert_eq!(MAC_SIZE_TOKEN_COUNT, 65);
        assert_eq!(MAC_SIZE_ENTRIES.len() + 1, MAC_SIZE_TOKEN_COUNT);

        for entry in MAC_SIZE_ENTRIES {
            for sz in ControlSize::ALL {
                let v = entry.values.for_size(sz);
                assert!(v.is_finite(), "{} at {:?} not finite", entry.name, sz);
                if entry.name != "Slider/Knob - Non-ticked Slider/Inset" {
                    assert!(v >= 0.0, "{} at {:?} negative: {}", entry.name, sz, v);
                }
            }
        }

        // Verify exact reference benchmarks across all 5 sizes.
        assert_eq!(GLOBAL_HEIGHT.for_size(ControlSize::Mini), 16.0);
        assert_eq!(GLOBAL_HEIGHT.for_size(ControlSize::Small), 20.0);
        assert_eq!(GLOBAL_HEIGHT.for_size(ControlSize::Medium), 24.0);
        assert_eq!(GLOBAL_HEIGHT.for_size(ControlSize::Large), 28.0);
        assert_eq!(GLOBAL_HEIGHT.for_size(ControlSize::ExtraLarge), 36.0);

        assert_eq!(BUTTON_RADIUS.for_size(ControlSize::Medium), 6.0);
        assert_eq!(BUTTON_RADIUS.for_size(ControlSize::Large), 1000.0);
        assert_eq!(BUTTON_RADIUS.for_size(ControlSize::ExtraLarge), 1000.0);

        let sw_med = SwitchSizeMetrics::for_size(ControlSize::Medium);
        assert_eq!((sw_med.track_width, sw_med.track_height), (54.0, 24.0));
        assert_eq!((sw_med.knob_width, sw_med.knob_height), (32.0, 20.0));
        assert_eq!((sw_med.knob_clicked_width, sw_med.knob_clicked_height), (50.0, 31.0));
    }

    #[test]
    fn window_container_and_overlay_metrics_match_macos27_spec() {
        assert_eq!(WINDOW_CORNER_RADIUS_DIP, 16.0);
        assert_eq!(UTILITY_PANEL_CORNER_RADIUS_DIP, 15.0);
        assert_eq!(TRAFFIC_LIGHTS_STANDARD_W_DIP, 68.0);
        assert_eq!(TRAFFIC_LIGHTS_STANDARD_H_DIP, 14.0);
        assert_eq!(TRAFFIC_LIGHTS_UTILITY_W_DIP, 44.0);
        assert_eq!(TRAFFIC_LIGHTS_UTILITY_H_DIP, 10.0);
        assert_eq!(UTILITY_TAB_ITEM_RADIUS_DIP, 9.0);
        assert_eq!(
            (
                TOOLBAR_BUTTON_SIZE_XL_DIP,
                TOOLBAR_BUTTON_GROUP_W_XL_DIP,
                TOOLBAR_POPUP_W_XL_DIP,
                TOOLBAR_PULLDOWN_W_XL_DIP,
                TOOLBAR_SEGMENTED_W_XL_DIP,
                TOOLBAR_SEARCH_W_XL_DIP,
            ),
            (36.0, 100.0, 63.0, 50.0, 145.0, 130.0)
        );
        assert_eq!(SIDEBAR_WIDTH_DIP, 240.0);
        assert_eq!(
            (
                SIDEBAR_GROUP_HEADER_SMALL_H_DIP,
                SIDEBAR_GROUP_HEADER_SMALL_SUBSEQUENT_H_DIP,
                SIDEBAR_GROUP_HEADER_MEDIUM_H_DIP,
                SIDEBAR_GROUP_HEADER_MEDIUM_SUBSEQUENT_H_DIP,
                SIDEBAR_GROUP_HEADER_LARGE_H_DIP,
                SIDEBAR_GROUP_HEADER_LARGE_SUBSEQUENT_H_DIP,
            ),
            (19.0, 34.0, 22.0, 39.0, 25.0, 43.0)
        );
        assert_eq!(
            (
                ALERT_WIDTH_DIP,
                ALERT_CORNER_RADIUS_DIP,
                ALERT_BUTTON_SIDE_BY_SIDE_H_DIP,
                ALERT_BUTTON_STACKED_H_DIP,
                ALERT_BUTTON_H_DIP,
            ),
            (260.0, 34.0, 32.0, 28.0, 28.0)
        );
        assert_eq!((SHEET_CORNER_RADIUS_DIP, SHEET_PADDING_DIP), (16.0, 0.0));
        assert_eq!((SAVE_DIALOG_SMALL_W_DIP, SAVE_DIALOG_SMALL_H_DIP), (390.0, 318.0));
        assert_eq!((SAVE_DIALOG_LARGE_W_DIP, SAVE_DIALOG_LARGE_H_DIP), (1000.0, 448.0));
        assert_eq!((POPOVER_CORNER_RADIUS_DIP, POPOVER_PADDING_DIP, POPOVER_GAP_DIP), (20.0, 20.0, 8.0));
        assert_eq!((MENU_CORNER_RADIUS_DIP, MENU_ITEM_RADIUS_DIP, MENU_SEPARATOR_SLOT_H_DIP), (12.0, 8.0, 11.0));
        assert_eq!((NOTIFICATION_W_DIP, NOTIFICATION_H_DIP, NOTIFICATION_CORNER_RADIUS_DIP), (344.0, 77.0, 20.0));
        assert_eq!((TOOLTIP_HEIGHT_DIP, TOOLTIP_CORNER_RADIUS_DIP), (18.0, 0.0));
        assert_eq!((FORM_CORNER_RADIUS_DIP, GROUP_BOX_CORNER_RADIUS_DIP), (12.0, 12.0));
        assert_eq!(
            (TABLE_HEADER_H_DIP, TABLE_HEADER_INNER_H_DIP, TABLE_ROW_H_DIP, TABLE_SELECTION_RADIUS_DIP),
            (28.0, 19.0, 20.0, 8.0)
        );
        assert_eq!((SCROLLBAR_TRACK_WIDTH_DIP, SCROLLBAR_INSET_DIP), (12.0, 3.0));
        assert_eq!(
            (
                MENUBAR_SHELL_HEIGHT_DIP,
                MENUBAR_REF_HEIGHT_DIP,
                MENUBAR_ITEM_RADIUS_DIP,
                MENUBAR_SELECTION_CAPSULE_RADIUS_DIP,
                DOCK_HEIGHT_DIP,
                DOCK_CORNER_RADIUS_DIP,
            ),
            (28.0, 45.0, 4.0, 100.0, 55.0, 15.0)
        );
    }
}
