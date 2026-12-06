//! macOS 27.0.2 push buttons, toggle buttons, icon buttons, and arrow buttons.
//!
//! Aligned with SwiftUI / macOS 27 `ButtonRole`:
//! `Default`, `Prominent`, `Destructive`, `ProminentDestructive`, `Tinted`, `Borderless`, `Glass`
//! (removing deprecated `Colored` and `Secondary` variants).
//! - `Mini` / `Small` / `Medium` use rounded corners (`4 / 5 / 6 DIP`), while `Large` / `ExtraLarge`
//!   automatically adopt full capsule pills (`1000.0 DIP`).
//! - All button labels (including `Prominent` and `ProminentDestructive`, `_Labels - Preferred
//!   4341:7625`) use SF Pro Medium (`510.0`).
//! - `Borderless` (`4341:2333`/`3261`) renders zero hover/press background rectangle and applies a
//!   single `0.50` foreground opacity when disabled (no double-dimming).
//! - `MacArrowButton` (`483:5553`) is circular (`r = 1000.0`) across all 5 sizes using
//!   `_Control BG/Controls` (`0.10 / 0.19 / 0.05` zero-stroke) and native `Arrow Button/Font Size`.
//! - Supports `interactions.md` §2.1 `ArmedInside` (`0.97`) / `ArmedOutside` (`1.0`) press escape
//!   and `90ms` `Return` / `Escape` keyboard visual pulse via [`MacButtonInteractionState`].

mod arrow_button;
mod icon_button;
mod interaction;
mod push_button;
mod surface;
mod toggle_button;

#[cfg(test)]
mod tests;

pub use arrow_button::MacArrowButton;
pub use icon_button::MacIconButton;
pub use interaction::{BUTTON_ARMED_PRESS_SCALE, BUTTON_KEY_PULSE_MS, MacButtonInteractionState};
pub use push_button::MacButton;
pub use surface::{ArrowDirection, ButtonRole};
pub use toggle_button::MacToggleButton;

use surface::{ButtonSurfaceArgs, apply_button_surface, button_icon_size, icon_button_glyph_size};

#[cfg(test)]
use rune::{El, el};
#[cfg(test)]
use crate::icons::MacIcon;
#[cfg(test)]
use crate::interaction::{PointerEndOutcome, PointerPhase};
#[cfg(test)]
use crate::theme::{ControlState, MacTheme};
#[cfg(test)]
use crate::tokens::sizes::{ButtonSizeMetrics, ControlSize};
#[cfg(test)]
use crate::tokens::typography::MacTypography;
