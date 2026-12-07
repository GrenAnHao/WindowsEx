//! Public event and callback types emitted by [`super::ClickThroughSubclass`] and
//! [`super::DockDragCaptureHandle`].

use std::path::PathBuf;
use std::sync::Arc;

use super::super::geometry::PointerModifiers;

/// File drop payload received via `WM_DROPFILES` on the Dock window.
#[derive(Debug, Clone, PartialEq)]
pub struct DockDropFilesEvent {
    pub paths: Vec<PathBuf>,
    pub client_x_px: i32,
    pub client_y_px: i32,
    pub client_x_dip: f32,
    pub client_y_dip: f32,
    pub dpi_scale: f32,
}

/// Pointer, 450ms long-press, and `WM_DROPFILES` events emitted by [`super::ClickThroughSubclass`].
#[derive(Debug, Clone, PartialEq)]
pub enum DockSurfaceEvent {
    PointerDown {
        client_x_px: i32,
        client_y_px: i32,
        client_x_dip: f32,
        client_y_dip: f32,
        screen_x: i32,
        screen_y: i32,
        modifiers: PointerModifiers,
        timestamp_ms: u64,
    },
    PointerMove {
        client_x_px: i32,
        client_y_px: i32,
        client_x_dip: f32,
        client_y_dip: f32,
        screen_x: i32,
        screen_y: i32,
        modifiers: PointerModifiers,
    },
    PointerUp {
        client_x_px: i32,
        client_y_px: i32,
        client_x_dip: f32,
        client_y_dip: f32,
        screen_x: i32,
        screen_y: i32,
        modifiers: PointerModifiers,
        held_ms: u64,
        dragged: bool,
    },
    LongPress {
        client_x_px: i32,
        client_y_px: i32,
        client_x_dip: f32,
        client_y_dip: f32,
        screen_x: i32,
        screen_y: i32,
        modifiers: PointerModifiers,
        held_ms: u64,
    },
    DropFiles(DockDropFilesEvent),
    PointerLeave,
    AnimTick,
    StateUpdated,
}

/// Callback invoked for [`DockSurfaceEvent`]s on the Dock window.
pub type DockSurfaceEventHook = Arc<dyn Fn(DockSurfaceEvent) + Send + Sync>;

/// Reason why an active Dock pointer-drag Win32 mouse capture was unexpectedly cancelled or lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockDragCaptureCancelReason {
    /// External `WM_CAPTURECHANGED` (another window or the OS took mouse capture; self-capture
    /// notifications with `lParam == hwnd` are ignored).
    CaptureChanged,
    /// `WM_CANCELMODE` (system modal dialog, focus interruption, Escape/Alt+Tab cancel, or Dock
    /// hidden while capturing).
    CancelMode,
    /// Subclass or Dock window teardown (`WM_NCDESTROY` or `Drop`) while pointer capture was active.
    Teardown,
}

/// Callback invoked when an active Dock pointer-drag mouse capture is unexpectedly cancelled or
/// released on teardown (`WM_CAPTURECHANGED`, `WM_CANCELMODE`, `WM_NCDESTROY`, or `Drop`).
///
/// Normal pointer release (`WM_LBUTTONUP`, which emits [`DockSurfaceEvent::PointerUp`]) and
/// explicit [`super::ClickThroughSubclass::end_pointer_drag_capture`] calls do not fire this hook.
pub type DockDragCancelHook = Arc<dyn Fn(DockDragCaptureCancelReason) + Send + Sync>;
