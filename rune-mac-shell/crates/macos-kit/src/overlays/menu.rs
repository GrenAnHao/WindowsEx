//! macOS 27 `MacMenu`, `MacMenuHeader`, `MacMenuSeparator`, `MacMenuItem`,
//! `Alt/Option` alternate resolution, `35ms/45ms/120ms` selection blink (`MenuConfirmFlashState`),
//! and `180ms` submenu Safe Triangle helper (`SubmenuSafeTriangle`).
//!
//! Aligned with Figma `Menus` (`207:14481`, `121:12600`, `4353:2293`, `483:7525`, `483:7601`,
//! `4353:3147`, `4353:3151`) and `interactions.md` §2.2:
//! - Concentric `12 / 8` radii (`MENU_CORNER_RADIUS_DIP = 12.0`, `MENU_ITEM_RADIUS_DIP = 8.0`,
//!   outer pad `5.0pt` -> `|12 - (8 + 5)| = 1.0 <= 1.0`).
//! - Dual hover states: neutral `Hover` (parent submenu `Cities >`) vs solid blue `#0069F9` +
//!   crisp white foreground `Hover + Key` (`483:7525`).
//! - Leading checkmark column (`U+100185`, `10pt Bold`) decoupled from inline item icon
//!   (`U+100241`, `MENU_SYMBOL_WIDTH`) so both coexist simultaneously (`T3-P0-10`).
//! - Bold `Menu/Font Size` headers (`10/11/13pt w=700`), `12×16` monospace keycap shortcut grid
//!   (`gap = 1.0`), `11.0pt` separator slot with `-1.333pt` horizontal bleed, and primary-colored
//!   submenu chevrons.

mod container;
mod interaction;
mod item;

pub use container::{
    MENU_SUBMENU_OVERLAP_X_DIP, MacMenu, MacMenuEntry, MacMenuHeader, MacMenuSeparator,
};
pub use interaction::{
    MENU_BLINK_FADEOUT_MS, MENU_BLINK_OFF_MS, MENU_BLINK_ON_MS, MENU_BLINK_TOTAL_MS,
    MenuConfirmFlashPhase, MenuConfirmFlashState, SUBMENU_SAFE_TRIANGLE_MS, SubmenuSafeTriangle,
};
pub use item::{MENU_HOVER_KEY_BLUE_HEX, MacMenuItem};

#[cfg(test)]
mod tests;
