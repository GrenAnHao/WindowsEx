//! macOS 27.0.2 Core Interactive Controls (Milestone 2).
//!
//! Every control shares a uniform declarative builder pattern (`.size(ControlSize)`,
//! `.context(SurfaceContext)`, `.state(ControlState)`, `.disabled(bool)`, callbacks,
//! `.build(&MacTheme) -> El`) with full AccessKit semantics and zero Win32 dependencies.

use std::cell::RefCell;
use std::rc::Rc;

use rune::{Color, El, Tx};

pub use crate::materials::{apply_focus_ring, apply_focus_ring_state};
pub use crate::theme::ControlState;
use crate::theme::{MacTheme, SurfaceContext};
use crate::tokens::sizes::ControlSize;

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

/// Resolves an effective `MacTheme` with optional builder-level `size` and `context` overrides.
#[inline]
pub(crate) fn resolved_theme(
    base: &MacTheme,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
) -> MacTheme {
    let mut th = *base;
    if let Some(s) = size {
        th = th.with_size(s);
    }
    if let Some(c) = context {
        th = th.with_context(c);
    }
    th
}

/// Resolves effective [`ControlState`], normalizing `.disabled(true)` into [`ControlState::Disabled`].
#[inline]
pub(crate) const fn effective_state(state: ControlState, disabled: bool) -> ControlState {
    if disabled {
        ControlState::Disabled
    } else {
        state
    }
}

/// Reads a `Copy` value from a shared `RefCell` without invoking `.get()`.
#[inline]
pub(crate) fn read_ref<T: Copy>(cell: &Rc<RefCell<T>>) -> T {
    *cell.borrow()
}

/// Writes a value into a shared `RefCell`.
#[inline]
pub(crate) fn write_ref<T>(cell: &Rc<RefCell<T>>, value: T) {
    *cell.borrow_mut() = value;
}

/// Bounds-checked slice element lookup without invoking `.get()`.
#[inline]
pub(crate) fn slice_at<T: Copy>(slice: &[T], index: usize) -> Option<T> {
    if index < slice.len() {
        Some(slice[index])
    } else {
        None
    }
}

/// Calibrated neutral hover overlay matching theme polarity and `SurfaceContext`.
#[inline]
pub(crate) fn hover_overlay_color(theme: &MacTheme) -> Color {
    let over_glass = theme.context == SurfaceContext::OverGlass;
    if theme.dark {
        Color::WHITE.alpha(if over_glass { 0.10 } else { 0.07 })
    } else {
        Color::BLACK.alpha(if over_glass { 0.08 } else { 0.05 })
    }
}

/// Calibrated neutral press overlay matching theme polarity and `SurfaceContext`.
#[inline]
pub(crate) fn press_overlay_color(theme: &MacTheme) -> Color {
    let over_glass = theme.context == SurfaceContext::OverGlass;
    if theme.dark {
        Color::WHITE.alpha(if over_glass { 0.16 } else { 0.12 })
    } else {
        Color::BLACK.alpha(if over_glass { 0.13 } else { 0.10 })
    }
}

/// Reusable cloneable press-callback collection for `controls` builders.
#[derive(Clone, Default)]
pub(crate) struct ControlActs(Vec<Rc<dyn Fn(El) -> El>>);

impl ControlActs {
    pub(crate) fn press<S: 'static>(&mut self, f: impl Fn(&mut S) + 'static) {
        let f = Rc::new(f);
        self.0.push(Rc::new(move |e: El| {
            let f = Rc::clone(&f);
            e.on_press(move |s: &mut S| f(s))
        }));
    }

    pub(crate) fn press_tx<S: 'static>(&mut self, f: impl Fn(&mut S, &mut Tx) + 'static) {
        let f = Rc::new(f);
        self.0.push(Rc::new(move |e: El| {
            let f = Rc::clone(&f);
            e.on_press_tx(move |s: &mut S, tx: &mut Tx| f(s, tx))
        }));
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn apply(&self, mut el: El, enabled: bool) -> El {
        if enabled {
            for attach in &self.0 {
                el = attach(el);
            }
        }
        el
    }
}
