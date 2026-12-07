//! macOS 27 `MacAlert`, `MacSheet`, and `MacSaveDialog` (`Small 390×318` / `Large 1000×448`).
//!
//! Aligned with Figma Track 5 (`4358:15435`, `171:9049`, `174:9424`, `4361:10562`, `682:4331`,
//! `T5-P0-01`..`T5-P0-04`, `T5-P1-01`..`T5-P1-03`, `T5-P2-01`, `T5-P2-03`, `T1-P0-07`) and
//! `interactions.md` §5.3:
//! - `MacAlert`: `260pt` wide, `r = 34pt` (`ALERT_CORNER_RADIUS_DIP`), `GlassTier::MediumLarge`,
//!   modal scrim using `palette.alert_overlay` (zero blur), `SideBySide 32pt` / `Stacked 28pt`
//!   capsule action buttons (`px = 8pt`, `13pt Medium 510`), text block `pad = [0, 6, 2, 6], gap =
//!   10pt` with `Labels/Primary` body, optional `64×64` app icon slot, and damped horizontal modal
//!   shake helper (`4px`, `180ms`, suppressed under `reduce_motion`).
//! - `MacSheet`: `r = 16pt`, full-bleed `0pt` default padding (`SHEET_PADDING_DIP`), Light zero
//!   border / Dark `1pt #FFF@0.20`, `ShadowElevation::WindowActive` (`r = 54 + r = 1`), `#000@0.20`
//!   parent dim, and nested secondary sheet `scale = 0.96` depth step.
//! - `MacSaveDialog`: `Small 390×318` (2-col `Save As / Tags / File Format / Where`) and `Large
//!   1000×448` (`210pt` full-height `MacSplitView` sidebar, 3-zone toolbar, 4-col `MacOutlineView`,
//!   and `New Folder`), `24pt r = 6pt px = 16pt` equal-width Cancel/Save & hug-width Delete/New
//!   Folder action buttons, and `#000@0.20` modal overlay.

mod alert;
mod save_dialog;
mod save_dialog_chrome;
mod save_dialog_large;
mod save_dialog_small;
mod shared;
mod sheet;

pub use alert::{
    ALERT_BUTTON_PX_DIP, ALERT_ICON_RADIUS_DIP, ALERT_ICON_SIZE_DIP, ALERT_SHAKE_AMPLITUDE_DIP,
    ALERT_SHAKE_DURATION_MS, AlertAction, AlertActionRole, AlertLayout, AlertLayoutMetrics,
    AlertModalShakeState, MacAlert, alert_layout_metrics,
};
pub use save_dialog::{
    MacSaveDialog, SAVE_DIALOG_BUTTON_H_DIP, SAVE_DIALOG_BUTTON_PX_DIP,
    SAVE_DIALOG_BUTTON_RADIUS_DIP, SaveDialogButtonMetrics, SaveDialogSize,
    save_dialog_button_metrics,
};
pub use sheet::{
    MacSheet, SHEET_MODAL_OVERLAY_ALPHA, SHEET_NESTED_DEPTH_SCALE, SHEET_REVEAL_INITIAL_SCALE,
    SheetMotionState, sheet_transition,
};

#[cfg(test)]
mod tests;
