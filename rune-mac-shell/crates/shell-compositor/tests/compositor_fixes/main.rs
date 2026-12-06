//! Integration tests for `shell-compositor` exports, Dock leave/timer/coalesced wakeup,
//! `MenuSurfaceSubclass` interactive rect & `WM_MOUSEMOVE` coalescing, popover shadow margin
//! circular DComp clips, atomic HUD/overlay hiding, and `OutsideClickDismissGuard` pause/rearm.
//!
//! Split by responsibility into topic modules; shared helpers live in [`common`].

mod common;

mod backdrop;
mod dock;
mod exports;
mod menu_surface;
mod popover;
mod hover;
