//! Pointer-drag mouse capture, `TME_LEAVE` hover reconciliation, and long-press cancellation.

use std::fmt;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowThreadProcessId, IsWindow, KillTimer, PostMessageW, WM_CANCELMODE,
};

use crate::{CompositorError, Result};

use super::super::geometry::sync_cursor_screen_point;
use super::super::guards::DOCK_LONG_PRESS_TIMER_ID;
use super::events::{DockDragCancelHook, DockSurfaceEvent};
use super::state::SubclassState;

#[inline]
pub(super) fn is_hwnd_owned_by_current_thread(hwnd: HWND) -> bool {
    // SAFETY: `GetWindowThreadProcessId` / `GetCurrentThreadId` are read-only thread queries.
    let owner_tid = unsafe { GetWindowThreadProcessId(hwnd, None) };
    owner_tid != 0 && owner_tid == unsafe { GetCurrentThreadId() }
}

pub(super) fn release_capture_if_held(hwnd: HWND, was_capturing: bool) {
    if is_hwnd_owned_by_current_thread(hwnd) {
        // SAFETY: Checking `GetCapture() == hwnd` guarantees we only release capture owned by this
        // Dock HWND and never disrupt another window's capture (e.g. MenuBar or PopoverWindow).
        if unsafe { GetCapture() } == hwnd {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    } else if was_capturing && unsafe { IsWindow(Some(hwnd)).as_bool() } {
        // SAFETY: `ReleaseCapture` only affects the calling thread; posting `WM_CANCELMODE`
        // releases capture asynchronously on the HWND's owning UI thread without blocking.
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CANCELMODE, WPARAM(0), LPARAM(0));
        }
    }
}

pub(super) fn begin_pointer_drag_capture_inner(hwnd: HWND, state: &SubclassState) -> Result<()> {
    if state.detached.load(Ordering::Acquire) || unsafe { !IsWindow(Some(hwnd)).as_bool() } {
        state.pointer_drag_capturing.store(false, Ordering::Release);
        return Err(CompositorError::InvalidHwnd(hwnd.0 as isize));
    }
    if state.regions.is_click_through_all() {
        state.pointer_drag_capturing.store(false, Ordering::Release);
        return Err(CompositorError::win32(
            "SetCapture",
            "cannot acquire pointer drag capture while Dock click-through-all (hidden) is active",
        ));
    }
    if !is_hwnd_owned_by_current_thread(hwnd) {
        return Err(CompositorError::win32(
            "SetCapture",
            "pointer drag capture must be acquired on the Dock HWND's owning UI thread",
        ));
    }
    cancel_long_press_inner(hwnd, state);
    state.pointer_drag_capturing.store(true, Ordering::Release);
    // SAFETY: `hwnd` is live and belongs to the current thread. Any synchronous self-capture
    // `WM_CAPTURECHANGED(lParam == hwnd)` is ignored by `subclass_proc`.
    unsafe {
        let _ = SetCapture(hwnd);
    }
    if unsafe { GetCapture() } != hwnd {
        state.pointer_drag_capturing.store(false, Ordering::Release);
        return Err(CompositorError::win32(
            "SetCapture",
            format!(
                "SetCapture did not bind mouse capture to Dock HWND 0x{:x}",
                hwnd.0 as isize
            ),
        ));
    }
    Ok(())
}

pub(super) fn arm_mouse_leave_tracking(hwnd: HWND, state: &SubclassState) {
    if !state.tracking_mouse_leave.swap(true, Ordering::AcqRel) {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        if unsafe { TrackMouseEvent(&mut tme) }.is_err() {
            state.tracking_mouse_leave.store(false, Ordering::Release);
        }
    }
}

pub(super) fn reconcile_hover_after_capture_end(
    hwnd: HWND,
    state: &SubclassState,
    known_client_xy: Option<(i32, i32)>,
) {
    let still_inside_regions = if state.regions.is_click_through_all() {
        false
    } else if let Some((cx, cy)) = known_client_xy {
        state.regions.contains_point(cx, cy)
    } else if let Some((sx, sy)) = sync_cursor_screen_point() {
        let mut pt = POINT { x: sx, y: sy };
        // SAFETY: `hwnd` is the active window receiving capture-end notification.
        let mapped = unsafe { ScreenToClient(hwnd, &mut pt).as_bool() };
        mapped && state.regions.contains_point(pt.x, pt.y)
    } else {
        false
    };

    if !still_inside_regions {
        state.tracking_mouse_leave.store(false, Ordering::Release);
        if state.dock_hovered.swap(false, Ordering::AcqRel) {
            state.emit(DockSurfaceEvent::PointerLeave);
        }
    } else if state.dock_hovered.load(Ordering::Acquire) {
        arm_mouse_leave_tracking(hwnd, state);
    }
}

pub(super) fn end_pointer_drag_capture_inner(hwnd: HWND, state: &SubclassState) -> bool {
    let was_capturing = state.pointer_drag_capturing.swap(false, Ordering::AcqRel);
    release_capture_if_held(hwnd, was_capturing);
    if was_capturing
        && is_hwnd_owned_by_current_thread(hwnd)
        && state.dock_hovered.load(Ordering::Acquire)
        && !state.regions.is_click_through_all()
        && unsafe { IsWindow(Some(hwnd)).as_bool() }
    {
        // Re-arm TME_LEAVE asynchronously so if the cursor is already outside the HWND, Win32
        // posts `WM_MOUSELEAVE` on the next message pump without synchronous re-entrancy.
        arm_mouse_leave_tracking(hwnd, state);
    }
    was_capturing
}

pub(super) fn cancel_long_press_inner(hwnd: HWND, state: &SubclassState) {
    if unsafe { IsWindow(Some(hwnd)).as_bool() } {
        unsafe {
            let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
        }
    }
    if let Ok(mut guard) = state.active_press.lock()
        && let Some(press) = guard.as_mut()
    {
        press.moved_beyond_threshold = true;
    }
}

/// Cloneable, lock-free handle to a [`super::ClickThroughSubclass`]'s Win32 pointer-drag capture state.
///
/// Allows UI event hooks and runtime handlers (e.g., `DockSurfaceEventHook`, Escape/fullscreen
/// cancellation) to engage, release, or query Dock pointer capture safely without locking the
/// outer compositor mutex that owns [`super::ClickThroughSubclass`].
#[derive(Clone)]
pub struct DockDragCaptureHandle {
    pub(super) hwnd: HWND,
    pub(super) state: Arc<SubclassState>,
}

// SAFETY: `DockDragCaptureHandle` only holds a raw Win32 `HWND` value and `Arc<SubclassState>`.
// Capture acquisition verifies thread ownership; release safely falls back to `PostMessageW(WM_CANCELMODE)`.
unsafe impl Send for DockDragCaptureHandle {}
unsafe impl Sync for DockDragCaptureHandle {}

impl fmt::Debug for DockDragCaptureHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DockDragCaptureHandle")
            .field("hwnd", &(self.hwnd.0 as isize))
            .field("capturing", &self.is_pointer_drag_capturing())
            .finish()
    }
}

impl DockDragCaptureHandle {
    /// Acquires Win32 mouse capture (`SetCapture`) for the Dock HWND during an active pointer drag
    /// and cancels any pending `450ms` long-press timer.
    pub fn begin_pointer_drag_capture(&self) -> Result<()> {
        begin_pointer_drag_capture_inner(self.hwnd, &self.state)
    }

    /// Unconditionally releases Win32 mouse capture (`ReleaseCapture`) if held by the Dock HWND.
    ///
    /// Returns `true` if pointer-drag capture was active prior to this call.
    pub fn end_pointer_drag_capture(&self) -> bool {
        end_pointer_drag_capture_inner(self.hwnd, &self.state)
    }

    /// Convenience toggle calling [`Self::begin_pointer_drag_capture`] when `active == true` or
    /// [`Self::end_pointer_drag_capture`] when `active == false`.
    pub fn set_pointer_drag_capture(&self, active: bool) -> Result<()> {
        if active {
            self.begin_pointer_drag_capture()
        } else {
            let _ = self.end_pointer_drag_capture();
            Ok(())
        }
    }

    /// Returns `true` while Dock pointer-drag mouse capture is active.
    #[inline]
    pub fn is_pointer_drag_capturing(&self) -> bool {
        self.state.pointer_drag_capturing.load(Ordering::Acquire)
    }

    /// Cancels any pending `450ms` Dock long-press timer for the current press gesture.
    pub fn cancel_long_press(&self) {
        cancel_long_press_inner(self.hwnd, &self.state);
    }

    /// Replaces or clears the [`DockDragCancelHook`] notified on unexpected capture loss
    /// (`WM_CAPTURECHANGED`, `WM_CANCELMODE`, or teardown).
    pub fn set_drag_cancel_hook(&self, on_cancel: Option<DockDragCancelHook>) {
        let mut guard = self
            .state
            .on_drag_cancel
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = on_cancel;
    }

    /// Returns `true` once the owning [`super::ClickThroughSubclass`] has detached (`Drop` or `WM_NCDESTROY`).
    #[inline]
    pub fn is_detached(&self) -> bool {
        self.state.detached.load(Ordering::Acquire)
    }

    /// Returns the raw `HWND` value as `isize`.
    #[inline]
    pub fn hwnd(&self) -> isize {
        self.hwnd.0 as isize
    }
}
