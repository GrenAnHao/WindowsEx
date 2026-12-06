//! Dual-mode trigger session state machine and Pop-Up baseline alignment math.

use super::POPUP_DUAL_MODE_HOLD_MS;

/// Phase of a macOS dual-mode Pop-Up / Pull-Down trigger (`interactions.md` §2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum PopupTriggerPhase {
    #[default]
    Closed,
    /// Menu opened immediately on `MouseDown`; awaiting `MouseUp` to classify `<200ms` vs `>=200ms`.
    TrackingInitialPress,
    /// Short click completed; menu stays open waiting for hover + second click or outside dismiss.
    OpenStay,
}

/// Outcome returned when `MouseUp` completes during a [`PopupMenuTriggerSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PopupTriggerRelease {
    NoOp,
    /// Short click (`< 200ms`): keep the menu open for subsequent hover and second click.
    StayOpen,
    /// Commit item `index` (either Press-Drag-Release `>= 200ms` or second click in `OpenStay`).
    CommitItem(usize),
    /// Dismiss menu without committing (released outside or canceled).
    Dismiss,
}

/// Dual-mode macOS Pop-Up / Pull-Down menu trigger controller (`interactions.md` §2.2):
/// 1. Opens immediately on `MouseDown` (never waiting for `MouseUp`).
/// 2. `< 200ms` release on trigger -> keeps menu open (`StayOpen`).
/// 3. `>= 200ms` release on an item -> commits immediately (`CommitItem`, Press-Drag-Release).
/// 4. `>= 200ms` release outside -> dismisses cleanly (`Dismiss`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PopupMenuTriggerSession {
    phase: PopupTriggerPhase,
    opened_at_ms: Option<u64>,
}

impl PopupMenuTriggerSession {
    #[inline]
    pub const fn new() -> Self {
        Self {
            phase: PopupTriggerPhase::Closed,
            opened_at_ms: None,
        }
    }

    #[inline]
    pub const fn phase(&self) -> PopupTriggerPhase {
        self.phase
    }

    #[inline]
    pub const fn is_open(&self) -> bool {
        !matches!(self.phase, PopupTriggerPhase::Closed)
    }

    /// Handles `MouseDown(Left)` on the trigger button at monotonic timestamp `now_ms`.
    /// Opens immediately if closed; toggles closed if already in `OpenStay`.
    pub fn on_trigger_mouse_down(&mut self, now_ms: u64) -> bool {
        match self.phase {
            PopupTriggerPhase::Closed => {
                self.phase = PopupTriggerPhase::TrackingInitialPress;
                self.opened_at_ms = Some(now_ms);
                true
            }
            PopupTriggerPhase::OpenStay => {
                self.dismiss();
                false
            }
            PopupTriggerPhase::TrackingInitialPress => true,
        }
    }

    /// Handles `MouseUp(Left)` at monotonic timestamp `now_ms` with optional `hovered_item`.
    pub fn on_mouse_up(
        &mut self,
        now_ms: u64,
        hovered_item: Option<usize>,
    ) -> PopupTriggerRelease {
        match self.phase {
            PopupTriggerPhase::Closed => PopupTriggerRelease::NoOp,
            PopupTriggerPhase::TrackingInitialPress => {
                let elapsed = self
                    .opened_at_ms
                    .map_or(0, |t0| now_ms.saturating_sub(t0));
                if elapsed < POPUP_DUAL_MODE_HOLD_MS && hovered_item.is_none() {
                    self.phase = PopupTriggerPhase::OpenStay;
                    PopupTriggerRelease::StayOpen
                } else if let Some(idx) = hovered_item {
                    self.dismiss();
                    PopupTriggerRelease::CommitItem(idx)
                } else if elapsed < POPUP_DUAL_MODE_HOLD_MS {
                    self.phase = PopupTriggerPhase::OpenStay;
                    PopupTriggerRelease::StayOpen
                } else {
                    self.dismiss();
                    PopupTriggerRelease::Dismiss
                }
            }
            PopupTriggerPhase::OpenStay => {
                self.dismiss();
                match hovered_item {
                    Some(idx) => PopupTriggerRelease::CommitItem(idx),
                    None => PopupTriggerRelease::Dismiss,
                }
            }
        }
    }

    /// Dismisses the open menu (e.g. `Escape` or outside click).
    #[inline]
    pub fn dismiss(&mut self) {
        self.phase = PopupTriggerPhase::Closed;
        self.opened_at_ms = None;
    }
}

/// Computed vertical placement for a `MacPopUpButton` menu aligning the checked item's baseline
/// 1:1 over the underlying trigger button (`interactions.md` §2.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupMenuBaselineAlignment {
    /// Computed top Y coordinate of the menu frame in viewport DIPs.
    pub menu_top_y: f32,
    /// Computed top Y coordinate of the checked row inside the viewport.
    pub checked_row_y: f32,
    /// Total unclamped height of the menu frame.
    pub menu_height: f32,
    /// `true` when the checked row overlaps the button baseline without viewport clamping.
    pub baseline_aligned: bool,
    /// `true` when the menu was clamped at the top edge and should show a top scroll arrow.
    pub show_top_overflow_arrow: bool,
    /// `true` when the menu was clamped at the bottom edge and should show a bottom scroll arrow.
    pub show_bottom_overflow_arrow: bool,
}

/// Computes the exact vertical offset so a `MacPopUpButton`'s currently checked row overlaps the
/// underlying button's text baseline 1:1 (`interactions.md` §2.2), clamping cleanly to
/// `[viewport_top, viewport_bottom]` and reporting top/bottom overflow scroll arrow visibility.
#[allow(clippy::too_many_arguments)]
pub fn compute_popup_checked_row_alignment(
    button_y: f32,
    button_h: f32,
    selected_index: usize,
    item_h: f32,
    menu_pad_y: f32,
    item_count: usize,
    viewport_top: f32,
    viewport_bottom: f32,
) -> PopupMenuBaselineAlignment {
    let count = item_count.max(1);
    let sel = selected_index.min(count - 1);
    let menu_height = menu_pad_y * 2.0 + item_h * count as f32;
    let target_row_y = button_y + (button_h - item_h) * 0.5;
    let ideal_top = target_row_y - (menu_pad_y + sel as f32 * item_h);

    let max_top = (viewport_bottom - menu_height).max(viewport_top);
    let clamped_top = ideal_top.clamp(viewport_top, max_top);
    let show_top_overflow_arrow = ideal_top < viewport_top - 0.25;
    let show_bottom_overflow_arrow = ideal_top + menu_height > viewport_bottom + 0.25;
    let checked_row_y = clamped_top + menu_pad_y + sel as f32 * item_h;

    PopupMenuBaselineAlignment {
        menu_top_y: clamped_top,
        checked_row_y,
        menu_height,
        baseline_aligned: (clamped_top - ideal_top).abs() < 0.25,
        show_top_overflow_arrow,
        show_bottom_overflow_arrow,
    }
}
