//! macOS 27.0.2 Core Interactive Controls (Milestone 2).
//!
//! Every control shares a uniform declarative builder pattern (`.size(ControlSize)`,
//! `.context(SurfaceContext)`, `.state(ControlState)`, `.disabled(bool)`, callbacks,
//! `.build(&MacTheme) -> El`) with full AccessKit semantics and zero Win32 dependencies.

pub use crate::materials::{apply_focus_ring, apply_focus_ring_state};
pub use crate::theme::ControlState;

mod acts;
mod state;

pub mod badge;
pub mod button;
pub mod disclosure;
pub mod field;
pub mod popup;
pub mod progress;
pub mod segmented;
pub mod slider;
pub mod stepper;
pub mod toggle;
pub mod well;

pub(crate) use acts::ControlActs;
pub(crate) use state::{
    effective_state, hover_overlay_color, press_overlay_color, read_ref, resolved_theme, slice_at,
    write_ref,
};

pub use badge::{BadgeStyle, DividerStyle, KeycapStyle, MacBadge, MacDivider, MacKeycap, MacTag, TagStyle};
pub use button::{
    ArrowDirection, BUTTON_ARMED_PRESS_SCALE, BUTTON_KEY_PULSE_MS, ButtonRole, MacArrowButton,
    MacButton, MacButtonInteractionState, MacIconButton, MacToggleButton,
};
pub use disclosure::{MacDisclosureButton, MacDisclosureGroup};
pub use field::{
    CARET_BLINK_PERIOD_MS, CARET_TYPING_SOLID_MS, CARET_WIDTH_DIP, CaretBlinkState,
    FOCUS_RING_ENTER_SPRING, FOCUS_RING_EXIT_SPRING, FOCUS_RING_INNER_SPREAD_DIP,
    FOCUS_RING_START_SPREAD_DIP, FOCUS_RING_TARGET_OUTER_SPREAD_DIP, MacComboBox, MacSearchField,
    MacSecureField, MacTextField, SearchFieldStyle,
};
pub use popup::{
    MacPopUpButton, MacPullDownButton, POPUP_DUAL_MODE_HOLD_MS, POPUP_ICONLESS_CIRCLE_RADIUS_DIP,
    POPUP_MENU_ANCHOR_GAP_DIP, PopupMenuBaselineAlignment, PopupMenuTriggerSession,
    PopupTriggerPhase, PopupTriggerRelease, compute_popup_checked_row_alignment,
};
pub use progress::{
    MacProgressBar, MacProgressRing, MacProgressSmoothing, MacSpinner,
    PROGRESS_DETERMINATE_SPRING, PROGRESS_INDETERMINATE_COMET_FRAC, PROGRESS_OUTLINE_WIDTH_DIP,
    PROGRESS_RING_STROKE_WIDTH_DIP, ProgressBarSize, ProgressRingSize, SPINNER_BLADE_OPACITIES,
    SPINNER_CONTAINER_OPACITY,
};
pub use segmented::{
    MacSegment, MacSegmentedControl, MacSegmentedScrubState, SEGMENTED_SEPARATOR_FADE_SECS,
    SegmentBox, SegmentedLayoutCache, SegmentedMode, SegmentedStyle,
    estimate_segment_label_width_dip,
};
pub use slider::{
    DIAL_DRAG_RANGE_PX, DIAL_FINE_SCRUB_SCALE, DIAL_MAX_ANGLE_DEG, DIAL_MIN_ANGLE_DEG,
    DIAL_PIP_WIDTH_DIP, DIAL_RUBBER_BAND_MAX_DEG, MacDial, MacDialInteraction, MacSlider,
    MacSliderInteraction, SLIDER_DETENT_RADIUS_PX, SLIDER_FINE_SCRUB_SCALE,
    SLIDER_TRACK_FLY_SPRING, SliderMode, apply_slider_magnetic_detent,
};
pub use stepper::{
    MacStepper, MacStepperInteraction, STEPPER_DRAG_PX_PER_STEP, StepperLayout, StepperPressPart,
};
pub use toggle::{
    CheckState, KIT_KNOB_COMPOSITE_ALPHA, MacCheckbox, MacPressArmInteraction, MacRadio,
    MacRadioGroup, MacSwitch, MacSwitchInteraction, RADIO_GROUP_HORIZONTAL_GAP,
    RADIO_GROUP_VERTICAL_GAP, SWITCH_FLICK_PROJECTION_SECS, SWITCH_PRE_PRESS_INSET,
    SWITCH_TAP_MAX_DURATION_MS, SwitchFrameSample, TOGGLE_ARMED_PRESS_SCALE, switch_knob_rect_at,
};
pub use well::{
    COLOR_WELL_INSET_DIP, COLOR_WHEEL_SIZE_DIP, ColorWellStyle, IMAGE_WELL_INSET_DIP,
    MacColorWell, MacColorWheel, MacImageWell,
};
