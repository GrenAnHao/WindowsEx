//! Centralized color system for `shell-ui` (core desktop chrome + desktop widgets).

mod chrome_polish;
mod core;
mod glass;
mod launchpad;
mod settings;
mod widgets;

pub use chrome_polish::*;
pub use core::*;
pub use glass::*;
pub use launchpad::*;
pub use settings::*;
pub use widgets::*;
