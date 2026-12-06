//! Dock `WM_NCHITTEST` click-through subclass, pointer/drag capture, and file-drop handling.

mod capture;
mod drop_files;
mod events;
mod handlers;
mod state;
mod subclass;

pub use capture::DockDragCaptureHandle;
pub use drop_files::set_drag_accept_files;
pub use events::{
    DockDragCancelHook, DockDragCaptureCancelReason, DockDropFilesEvent, DockSurfaceEvent,
    DockSurfaceEventHook,
};
pub use subclass::ClickThroughSubclass;

#[cfg(test)]
#[allow(unused_imports)]
pub(super) use drop_files::decode_utf16_nul_truncated;
pub(super) use drop_files::decode_utf16_ptr_bounded;
#[cfg(test)]
#[allow(unused_imports)]
pub(super) use handlers::exceeds_drag_threshold;
