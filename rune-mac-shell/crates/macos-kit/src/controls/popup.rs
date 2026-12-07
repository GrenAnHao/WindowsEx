//! macOS 27.0.2 `MacPopUpButton` and `MacPullDownButton`.
//!
//! Per macOS 27.0.2 specification (`207:14484`, `T3-P1-08`..`T3-P1-10`, `interactions.md` §2.2):
//! - `MacPopUpButton` (`121:11978`):
//!   - `show_label(true)` (`218:4483`): `pl = POPUP_INSET_LEFT`, `pr = 0`, `gap = 8.0`, trailing
//!     `Double Chevron` box strictly `h × h` with `POPUP_CHEVRON_FONT_SIZE` (`10/11/11/13/13`).
//!   - `show_label(false)` (`4356:7769`): strictly circular `h × h` (`r = 100.0`, `pad = 0.0`).
//! - `MacPullDownButton` (`202:2935`):
//!   - Chevron font size binds `DISCLOSURE_FONT_SIZE` (`10/10/13/13/13`), `pr = 0`, `gap = 8.0`,
//!     trailing `Chevron` box strictly `h × h`.
//! - Both open menus with `6.0pt` vertical anchor gap (`4354:7857..7906`), standard concentric menu
//!   padding (`outer px = 5`, `row px = 7`, `py = 5`, `gap = 0`, `r_item = 8.0`), and expose
//!   `interactions.md` §2.2 dual-mode (`MouseDown` immediate open, `< 200ms` click-stay vs
//!   `>= 200ms` press-drag-release) and Pop-Up checked-row baseline alignment helpers.

mod popup_button;
mod pull_down_button;
mod shared;
mod trigger_session;

#[cfg(test)]
mod tests;

pub use popup_button::MacPopUpButton;
pub use pull_down_button::MacPullDownButton;
pub use shared::{
    POPUP_DUAL_MODE_HOLD_MS, POPUP_ICONLESS_CIRCLE_RADIUS_DIP, POPUP_MENU_ANCHOR_GAP_DIP,
};
pub use trigger_session::{
    PopupMenuBaselineAlignment, PopupMenuTriggerSession, PopupTriggerPhase, PopupTriggerRelease,
    compute_popup_checked_row_alignment,
};

use shared::{
    MENU_CONCENTRIC_ROW_PAD_X_DIP, PopupCloseCb, PopupFocusChain, PopupSelectCb, PopupToggleChain,
    build_popup_menu_shell, style_popup_trigger_surface,
};
