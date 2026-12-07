use std::fmt;
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock, TryLockError};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, HDROP,
    RemoveWindowSubclass, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowThreadProcessId, HTCLIENT, HTTRANSPARENT, IsWindow, KillTimer, MA_NOACTIVATE, MSG,
    PM_REMOVE, PeekMessageW, PostMessageW, SetTimer, WM_CANCELMODE, WM_CAPTURECHANGED,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DROPFILES, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOVE, WM_NCDESTROY,
    WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SIZE, WM_TIMER,
    WM_WINDOWPOSCHANGED,
};

use crate::timer::HighResTimerPeriodGuard;
use crate::window_style::{get_hwnd_dpi_scale, validate_hwnd};
use crate::{CompositorError, Result};

use super::geometry::{
    InteractiveHitRegions, PointerModifiers, RectPx, client_to_screen_px, decode_lparam_screen_xy,
    modifiers_from_mouse_wparam, sync_cursor_screen_point, validate_and_complete_paint,
};
use super::guards::{
    DOCK_ANIM_TIMER_ID, DOCK_ANIM_TIMER_INTERVAL_MS, DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP,
    DOCK_LONG_PRESS_MS, DOCK_LONG_PRESS_TIMER_ID, MK_LBUTTON_MASK, NEXT_SUBCLASS_ID,
    PendingDpiReposition, PendingDpiSlot, PendingGeometryChange, WM_APP_STATE_UPDATED,
    WM_MOUSELEAVE_MSG, decode_wm_dpichanged, decode_wm_windowpos, is_applying_dpi_sync,
    is_repositioning_hwnd, post_wm_app_state_updated,
};
use super::menu_surface::{DisplayChangeHook, DisplayChangeKind};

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

/// Pointer, 450ms long-press, and `WM_DROPFILES` events emitted by [`ClickThroughSubclass`].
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
/// explicit [`ClickThroughSubclass::end_pointer_drag_capture`] calls do not fire this hook.
pub type DockDragCancelHook = Arc<dyn Fn(DockDragCaptureCancelReason) + Send + Sync>;

/// Enables or disables `DragAcceptFiles` (`WM_DROPFILES`) on `hwnd`.
pub fn set_drag_accept_files(hwnd: isize, accept: bool) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    // SAFETY: `hwnd_win` passed `IsWindow` validation.
    unsafe {
        DragAcceptFiles(hwnd_win, accept);
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(super) struct DockPressState {
    down_client_px: (i32, i32),
    down_physical_cursor_px: Option<(i32, i32)>,
    down_at: Instant,
    modifiers: PointerModifiers,
    moved_beyond_threshold: bool,
    long_press_fired: bool,
}

/// Shared state passed via `dwRefData` to [`subclass_proc`].
pub(super) struct SubclassState {
    regions: InteractiveHitRegions,
    /// Ensures the subclass's `Arc` refcount is reclaimed exactly once across `WM_NCDESTROY` and `Drop`.
    detached: AtomicBool,
    file_drop_enabled: AtomicBool,
    long_press_enabled: AtomicBool,
    dock_hovered: Arc<AtomicBool>,
    pointer_dirty: Arc<AtomicBool>,
    vsync_hover_sampling: AtomicBool,
    has_active_press: AtomicBool,
    cached_dpi_scale_bits: AtomicU32,
    tracking_mouse_leave: AtomicBool,
    anim_timer_active: AtomicBool,
    anim_timer_period: Mutex<Option<HighResTimerPeriodGuard>>,
    state_update_pending: AtomicBool,
    pointer_drag_capturing: AtomicBool,
    is_repositioning_hwnd: Arc<AtomicBool>,
    paint_suppressed: AtomicBool,
    pending_dpi: Arc<PendingDpiSlot>,
    on_event: RwLock<Option<DockSurfaceEventHook>>,
    on_drag_cancel: RwLock<Option<DockDragCancelHook>>,
    on_display_change: RwLock<Option<DisplayChangeHook>>,
    active_press: Mutex<Option<DockPressState>>,
    epoch: Instant,
}

impl SubclassState {
    #[inline]
    fn cached_dpi_scale(&self, hwnd: HWND) -> f32 {
        let s = f32::from_bits(self.cached_dpi_scale_bits.load(Ordering::Acquire));
        if s.is_finite() && s >= 0.5 {
            s
        } else {
            let live = get_hwnd_dpi_scale(hwnd.0 as isize).max(0.5);
            self.cached_dpi_scale_bits
                .store(live.to_bits(), Ordering::Release);
            live
        }
    }

    #[inline]
    fn update_cached_dpi_scale(&self, scale: f32) {
        if scale.is_finite() && scale >= 0.5 {
            self.cached_dpi_scale_bits
                .store(scale.to_bits(), Ordering::Release);
        }
    }

    fn emit(&self, event: DockSurfaceEvent) {
        let cb = self
            .on_event
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb(event);
        }
    }

    fn emit_drag_cancel(&self, reason: DockDragCaptureCancelReason) {
        let cb = self
            .on_drag_cancel
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb(reason);
        }
    }

    fn try_emit_display_change(&self, kind: DisplayChangeKind) {
        let cb = match self.on_display_change.try_read() {
            Ok(guard) => guard.clone(),
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().clone(),
            Err(TryLockError::WouldBlock) => None,
        };
        if let Some(cb) = cb {
            cb(kind);
        }
    }

    fn take_drag_cancel_hook(&self) -> Option<DockDragCancelHook> {
        self.on_drag_cancel
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    fn clear_hooks(&self) {
        *self
            .on_event
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .on_drag_cancel
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .on_display_change
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    fn elapsed_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }
}

#[inline]
fn is_hwnd_owned_by_current_thread(hwnd: HWND) -> bool {
    // SAFETY: `GetWindowThreadProcessId` / `GetCurrentThreadId` are read-only thread queries.
    let owner_tid = unsafe { GetWindowThreadProcessId(hwnd, None) };
    owner_tid != 0 && owner_tid == unsafe { GetCurrentThreadId() }
}

fn release_capture_if_held(hwnd: HWND, was_capturing: bool) {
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

fn begin_pointer_drag_capture_inner(hwnd: HWND, state: &SubclassState) -> Result<()> {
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

fn arm_mouse_leave_tracking(hwnd: HWND, state: &SubclassState) {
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

fn reconcile_hover_after_capture_end(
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

fn end_pointer_drag_capture_inner(hwnd: HWND, state: &SubclassState) -> bool {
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

fn cancel_long_press_inner(hwnd: HWND, state: &SubclassState) {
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

/// Cloneable, lock-free handle to a [`ClickThroughSubclass`]'s Win32 pointer-drag capture state.
///
/// Allows UI event hooks and runtime handlers (e.g., `DockSurfaceEventHook`, Escape/fullscreen
/// cancellation) to engage, release, or query Dock pointer capture safely without locking the
/// outer compositor mutex that owns [`ClickThroughSubclass`].
#[derive(Clone)]
pub struct DockDragCaptureHandle {
    hwnd: HWND,
    state: Arc<SubclassState>,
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

    /// Returns `true` once the owning [`ClickThroughSubclass`] has detached (`Drop` or `WM_NCDESTROY`).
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


/// RAII guard for an installed `comctl32` `WM_NCHITTEST` click-through subclass.
///
/// Automatically detaches on `WM_NCDESTROY` (reclaiming the `Arc` state without leaking) and also
/// detaches cleanly on `Drop` if the window is still alive.
pub struct ClickThroughSubclass {
    hwnd: HWND,
    subclass_id: usize,
    state: Arc<SubclassState>,
    raw_ref_ptr: *const SubclassState,
}

// SAFETY: `ClickThroughSubclass` only holds an `HWND` handle, numeric ID, and `Arc<SubclassState>`.
// Dropping it from the UI thread removes the subclass; `regions()` is `Send + Sync`.
unsafe impl Send for ClickThroughSubclass {}

impl ClickThroughSubclass {
    /// Installs the `WM_NCHITTEST` click-through subclass on `hwnd`.
    pub fn install(hwnd: isize, regions: InteractiveHitRegions) -> Result<Self> {
        Self::install_with_events(hwnd, regions, false, None)
    }

    /// Installs the Dock `WM_NCHITTEST` click-through subclass with optional `WM_DROPFILES`
    /// (`DragAcceptFiles`) and pointer/450ms long-press event forwarding.
    pub fn install_with_events(
        hwnd: isize,
        regions: InteractiveHitRegions,
        enable_file_drop: bool,
        on_event: Option<DockSurfaceEventHook>,
    ) -> Result<Self> {
        if hwnd == 0 {
            return Err(CompositorError::InvalidHwnd(hwnd));
        }
        let hwnd_win = HWND(hwnd as *mut _);
        // SAFETY: `IsWindow` safely validates any HWND value.
        if unsafe { !IsWindow(Some(hwnd_win)).as_bool() } {
            return Err(CompositorError::InvalidHwnd(hwnd));
        }

        let subclass_id = NEXT_SUBCLASS_ID.fetch_add(1, Ordering::Relaxed);
        let initial_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        let state = Arc::new(SubclassState {
            regions,
            detached: AtomicBool::new(false),
            file_drop_enabled: AtomicBool::new(enable_file_drop),
            long_press_enabled: AtomicBool::new(true),
            dock_hovered: Arc::new(AtomicBool::new(false)),
            pointer_dirty: Arc::new(AtomicBool::new(false)),
            vsync_hover_sampling: AtomicBool::new(false),
            has_active_press: AtomicBool::new(false),
            cached_dpi_scale_bits: AtomicU32::new(initial_scale.to_bits()),
            tracking_mouse_leave: AtomicBool::new(false),
            anim_timer_active: AtomicBool::new(false),
            anim_timer_period: Mutex::new(None),
            state_update_pending: AtomicBool::new(false),
            pointer_drag_capturing: AtomicBool::new(false),
            is_repositioning_hwnd: Arc::new(AtomicBool::new(false)),
            paint_suppressed: AtomicBool::new(false),
            pending_dpi: Arc::new(PendingDpiSlot::new()),
            on_event: RwLock::new(on_event),
            on_drag_cancel: RwLock::new(None),
            on_display_change: RwLock::new(None),
            active_press: Mutex::new(None),
            epoch: Instant::now(),
        });
        let raw_ref_ptr = Arc::into_raw(Arc::clone(&state));

        // SAFETY: `hwnd_win` is a live window and `raw_ref_ptr` stays alive until either
        // `WM_NCDESTROY` or `Drop` calls `RemoveWindowSubclass` and reclaims the `Arc`.
        let installed = unsafe {
            SetWindowSubclass(
                hwnd_win,
                Some(subclass_proc),
                subclass_id,
                raw_ref_ptr as usize,
            )
            .as_bool()
        };

        if !installed {
            // Reclaim the leaked strong ref immediately on failure.
            // SAFETY: `SetWindowSubclass` failed so `subclass_proc` will never observe `raw_ref_ptr`.
            unsafe {
                drop(Arc::from_raw(raw_ref_ptr));
            }
            return Err(CompositorError::win32(
                "SetWindowSubclass",
                format!("failed to install click-through subclass on HWND 0x{hwnd:x}"),
            ));
        }

        if enable_file_drop {
            unsafe {
                DragAcceptFiles(hwnd_win, true);
            }
        }

        Ok(Self {
            hwnd: hwnd_win,
            subclass_id,
            state,
            raw_ref_ptr,
        })
    }

    /// Replaces or clears the [`DockSurfaceEventHook`] callback.
    pub fn set_event_hook(&self, on_event: Option<DockSurfaceEventHook>) {
        let mut guard = self
            .state
            .on_event
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = on_event;
    }

    /// Replaces or clears the [`DockDragCancelHook`] callback invoked when an active pointer-drag
    /// capture is unexpectedly cancelled (`WM_CAPTURECHANGED`, `WM_CANCELMODE`, or teardown).
    pub fn set_drag_cancel_hook(&self, on_cancel: Option<DockDragCancelHook>) {
        let mut guard = self
            .state
            .on_drag_cancel
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = on_cancel;
    }

    /// Replaces or clears the [`DisplayChangeHook`] callback invoked when this Dock window
    /// receives `WM_DISPLAYCHANGE` or `WM_DPICHANGED` (after `DefSubclassProc` updates Win32/winit
    /// state), enabling debounced multi-monitor reconciliation without polling.
    pub fn set_display_change_hook(&self, on_display_change: Option<DisplayChangeHook>) {
        let mut guard = self
            .state
            .on_display_change
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = on_display_change;
    }

    /// Returns a cloneable, lock-free [`DockDragCaptureHandle`] for toggling or querying pointer
    /// drag capture from UI event hooks and runtime cancellation paths.
    pub fn drag_capture_handle(&self) -> DockDragCaptureHandle {
        DockDragCaptureHandle {
            hwnd: self.hwnd,
            state: Arc::clone(&self.state),
        }
    }

    /// Acquires Win32 mouse capture (`SetCapture`) for this Dock window during an active pointer
    /// drag and immediately cancels any pending `450ms` long-press timer.
    pub fn begin_pointer_drag_capture(&self) -> Result<()> {
        begin_pointer_drag_capture_inner(self.hwnd, &self.state)
    }

    /// Unconditionally releases Win32 mouse capture (`ReleaseCapture`) if held by this Dock window.
    ///
    /// Returns `true` if pointer-drag capture was active prior to this call.
    pub fn end_pointer_drag_capture(&self) -> bool {
        end_pointer_drag_capture_inner(self.hwnd, &self.state)
    }

    /// Enables or disables Win32 pointer-drag mouse capture on this Dock window.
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

    /// Cancels any pending `450ms` long-press timer for the active press without disabling future
    /// long-press detection.
    pub fn cancel_long_press(&self) {
        cancel_long_press_inner(self.hwnd, &self.state);
    }

    /// Enables or disables `DragAcceptFiles` (`WM_DROPFILES`) on the bound Dock window.
    pub fn set_file_drop_enabled(&self, enabled: bool) -> Result<()> {
        if unsafe { !IsWindow(Some(self.hwnd)).as_bool() } {
            return Err(CompositorError::InvalidHwnd(self.hwnd.0 as isize));
        }
        self.state
            .file_drop_enabled
            .store(enabled, Ordering::Release);
        unsafe {
            DragAcceptFiles(self.hwnd, enabled);
        }
        Ok(())
    }

    /// Returns `true` if `DragAcceptFiles` is currently enabled on this subclass.
    pub fn is_file_drop_enabled(&self) -> bool {
        self.state.file_drop_enabled.load(Ordering::Acquire)
    }

    /// Enables or disables 450ms long-press timer detection on Dock left-button presses.
    pub fn set_long_press_enabled(&self, enabled: bool) {
        self.state
            .long_press_enabled
            .store(enabled, Ordering::Release);
        if !enabled {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), DOCK_LONG_PRESS_TIMER_ID);
            }
            if let Ok(mut guard) = self.state.active_press.lock() {
                *guard = None;
            }
        }
    }

    /// Starts or stops the repeating `8ms` Dock animation frame timer (`DOCK_ANIM_TIMER_ID`),
    /// holding an on-demand `1 ms` [`HighResTimerPeriodGuard`] strictly while active so Win32
    /// `SetTimer` is never quantized down to the default `15.625 ms` (64 Hz) clock tick.
    pub fn set_anim_timer_active(&self, active: bool) {
        if active {
            if self.state.detached.load(Ordering::Acquire)
                || unsafe { !IsWindow(Some(self.hwnd)).as_bool() }
            {
                self.state.anim_timer_active.store(false, Ordering::Release);
                if let Ok(mut guard) = self.state.anim_timer_period.lock() {
                    *guard = None;
                }
                return;
            }
            if !self.state.anim_timer_active.swap(true, Ordering::AcqRel) {
                if let Ok(mut guard) = self.state.anim_timer_period.lock()
                    && guard.is_none()
                {
                    *guard = Some(HighResTimerPeriodGuard::acquire());
                }
                let timer = unsafe {
                    SetTimer(
                        Some(self.hwnd),
                        DOCK_ANIM_TIMER_ID,
                        DOCK_ANIM_TIMER_INTERVAL_MS,
                        None,
                    )
                };
                if timer == 0 {
                    self.state.anim_timer_active.store(false, Ordering::Release);
                    if let Ok(mut guard) = self.state.anim_timer_period.lock() {
                        *guard = None;
                    }
                }
            }
        } else if self.state.anim_timer_active.swap(false, Ordering::AcqRel) {
            if let Ok(mut guard) = self.state.anim_timer_period.lock() {
                *guard = None;
            }
            if unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), DOCK_ANIM_TIMER_ID);
                }
            }
        }
    }

    /// Returns `true` if the `8ms` Dock animation frame timer is currently active.
    pub fn is_anim_timer_active(&self) -> bool {
        self.state.anim_timer_active.load(Ordering::Acquire)
    }

    /// Coalesces and posts [`WM_APP_STATE_UPDATED`] to this Dock window's message loop.
    pub fn post_state_updated(&self) -> bool {
        if self.state.detached.load(Ordering::Acquire) {
            return false;
        }
        post_wm_app_state_updated(self.hwnd.0 as isize, &self.state.state_update_pending)
    }

    /// Enables or disables VSync hover sampling mode on `WM_MOUSEMOVE`.
    ///
    /// When enabled, passive hover `WM_MOUSEMOVE` messages (no mouse button pressed and no active
    /// drag capture) execute a `< 0.02 ms` lock-free fast path that only sets the atomic
    /// `pointer_dirty` flag and requests a coalesced next-frame wakeup without forwarding 500–1000 Hz
    /// hover storms to `DefSubclassProc`/winit or running layout/Present synchronously. Click
    /// messages (`WM_LBUTTONDOWN` / `WM_RBUTTONDOWN` / `WM_LBUTTONDBLCLK` / button-up) synchronize
    /// pointer coordinates directly before forwarding so clicks remain pixel-accurate.
    pub fn set_vsync_hover_sampling(&self, enabled: bool) {
        self.state
            .vsync_hover_sampling
            .store(enabled, Ordering::Release);
    }

    /// Returns `true` if VSync hover sampling fast-path mode is active on `WM_MOUSEMOVE`.
    #[inline]
    pub fn is_vsync_hover_sampling(&self) -> bool {
        self.state.vsync_hover_sampling.load(Ordering::Acquire)
    }

    /// Updates the cached DPI scale factor used inside hot Win32 pointer handlers so `WM_MOUSEMOVE`
    /// never calls `GetDpiForMonitor` per message.
    #[inline]
    pub fn set_cached_dpi_scale(&self, scale: f32) {
        self.state.update_cached_dpi_scale(scale);
    }

    /// Atomically clears and returns whether pointer hover state became dirty since the last frame.
    #[inline]
    pub fn take_pointer_dirty(&self) -> bool {
        self.state.pointer_dirty.swap(false, Ordering::AcqRel)
    }

    /// Returns `true` if pointer hover state is currently marked dirty for the next VSync frame.
    #[inline]
    pub fn is_pointer_dirty(&self) -> bool {
        self.state.pointer_dirty.load(Ordering::Acquire)
    }

    /// Returns `true` if the Win32 subclass currently considers the cursor inside the Dock hit region.
    #[inline]
    pub fn is_dock_hovered(&self) -> bool {
        self.state.dock_hovered.load(Ordering::Acquire)
    }

    /// Returns a lock-free atomic handle to the `pointer_dirty` latch for VSync frame polling.
    #[inline]
    pub fn pointer_dirty_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.state.pointer_dirty)
    }

    /// Returns a lock-free atomic handle tracking whether the cursor is currently inside Dock.
    #[inline]
    pub fn dock_hovered_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.state.dock_hovered)
    }

    /// Marks whether this window is actively executing a cross-monitor `SetWindowPos` relocation.
    ///
    /// Prefer [`RepositionGuard::enter`] or [`crate::reposition_window_px_atomic`] for automatic
    /// RAII scoping; this method is provided for callers that hold the flag explicitly.
    #[inline]
    pub fn set_repositioning_hwnd(&self, repositioning: bool) {
        self.state
            .is_repositioning_hwnd
            .store(repositioning, Ordering::Release);
    }

    /// Returns `true` if either [`RepositionGuard`] or [`Self::set_repositioning_hwnd`] is active
    /// for this window.
    #[inline]
    pub fn is_repositioning_hwnd(&self) -> bool {
        is_repositioning_hwnd(self.hwnd.0 as isize)
            || self.state.is_repositioning_hwnd.load(Ordering::Acquire)
    }

    /// Returns a cloneable lock-free handle to this subclass's `is_repositioning_hwnd` flag.
    #[inline]
    pub fn repositioning_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.state.is_repositioning_hwnd)
    }

    /// Suppresses `WM_PAINT` forwarding while the window is settled hidden (`opacity == 0`),
    /// calling `ValidateRect(Some(hwnd), None)` before returning `LRESULT(0)` to prevent infinite
    /// `WM_PAINT` loops.
    #[inline]
    pub fn set_paint_suppressed(&self, suppressed: bool) {
        self.state
            .paint_suppressed
            .store(suppressed, Ordering::Release);
    }

    /// Returns `true` when `WM_PAINT` is suppressed (auto-validated) for this window.
    #[inline]
    pub fn is_paint_suppressed(&self) -> bool {
        self.state.paint_suppressed.load(Ordering::Acquire)
    }

    /// Returns a cloneable lock-free handle to the deferred DPI/geometry dirty slot so the main
    /// event loop can poll [`PendingDpiSlot::take_pending_dpi_change`] without locking the
    /// compositor state mutex.
    #[inline]
    pub fn pending_dpi_slot(&self) -> Arc<PendingDpiSlot> {
        Arc::clone(&self.state.pending_dpi)
    }

    /// Atomically takes and clears any deferred `WM_DPICHANGED` payload captured lock-free.
    #[inline]
    pub fn take_pending_dpi_change(&self) -> Option<PendingDpiReposition> {
        self.state.pending_dpi.take_pending_dpi_change()
    }

    /// Atomically takes and clears any deferred `WM_WINDOWPOSCHANGED` / `WM_SIZE` / `WM_MOVE`
    /// geometry update captured while repositioning.
    #[inline]
    pub fn take_pending_geometry_change(&self) -> Option<PendingGeometryChange> {
        self.state.pending_dpi.take_pending_geometry_change()
    }

    /// Returns a reference to the shared [`InteractiveHitRegions`] bound to this window.
    pub fn regions(&self) -> &InteractiveHitRegions {
        &self.state.regions
    }

    /// Restricts `WM_NCHITTEST` `HTCLIENT` hit-testing to a single local client-space rectangle
    /// (`Some(r)` with non-empty extent), or switches the entire window to `HTTRANSPARENT` when
    /// `None` (or empty rectangle).
    pub fn set_interactive_client_rect(&self, rect: Option<RectPx>) {
        match rect {
            Some(r) if r.width() > 0 && r.height() > 0 => {
                self.state.regions.set_single_region(r);
                self.state.regions.set_click_through_all(false);
            }
            _ => {
                self.state.regions.set_click_through_all(true);
                self.state.regions.clear();
            }
        }
    }

    /// Returns the currently installed interactive client hit rectangle, if `HTCLIENT` is active.
    pub fn interactive_client_rect(&self) -> Option<RectPx> {
        if self.state.regions.is_click_through_all() {
            return None;
        }
        self.state.regions.regions().into_iter().next()
    }

    /// Returns the unique monotonic `comctl32` subclass ID assigned to this instance.
    #[inline]
    pub fn subclass_id(&self) -> usize {
        self.subclass_id
    }

    /// Returns `true` once this subclass has been detached (`WM_NCDESTROY` or teardown).
    #[inline]
    pub fn is_detached(&self) -> bool {
        self.state.detached.load(Ordering::Acquire)
    }

    /// Returns the raw `HWND` value as `isize`.
    pub fn hwnd(&self) -> isize {
        self.hwnd.0 as isize
    }
}

impl Drop for ClickThroughSubclass {
    fn drop(&mut self) {
        let was_capturing = self
            .state
            .pointer_drag_capturing
            .swap(false, Ordering::AcqRel);
        let cancel_cb = self.state.take_drag_cancel_hook();
        self.state.clear_hooks();
        release_capture_if_held(self.hwnd, was_capturing);
        if was_capturing && let Some(cb) = cancel_cb {
            cb(DockDragCaptureCancelReason::Teardown);
        }
        if self.state.detached.load(Ordering::Acquire) {
            return;
        }
        self.state.anim_timer_active.store(false, Ordering::Release);
        if let Ok(mut guard) = self.state.anim_timer_period.lock() {
            *guard = None;
        }
        // SAFETY: `RemoveWindowSubclass` is safe on a live HWND; checking `IsWindow` first avoids
        // calling into comctl32 for an already-destroyed HWND.
        let removed = unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = KillTimer(Some(self.hwnd), DOCK_LONG_PRESS_TIMER_ID);
                let _ = KillTimer(Some(self.hwnd), DOCK_ANIM_TIMER_ID);
                if self.state.file_drop_enabled.load(Ordering::Acquire) {
                    DragAcceptFiles(self.hwnd, false);
                }
                RemoveWindowSubclass(self.hwnd, Some(subclass_proc), self.subclass_id).as_bool()
            } else {
                // Window already destroyed without us observing WM_NCDESTROY (e.g. abnormal teardown).
                true
            }
        };

        if removed && !self.state.detached.swap(true, Ordering::AcqRel) {
            // SAFETY: Subclass is now removed (or HWND destroyed), and `detached` transitioned
            // `false -> true` exactly once, so we own the sole callback strong ref.
            unsafe {
                drop(Arc::from_raw(self.raw_ref_ptr));
            }
        }
    }
}

struct HdropFinishGuard(HDROP);

impl Drop for HdropFinishGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: `self.0` is a valid `HDROP` from `WM_DROPFILES` owned until `DragFinish`.
            unsafe {
                DragFinish(self.0);
            }
        }
    }
}

/// Decodes a UTF-16 slice up to the first NUL (`0`) code unit, avoiding embedded NULs from
/// fixed-size or oversized Win32 output buffers.
pub(super) fn decode_utf16_nul_truncated(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Decodes a bounded NUL-terminated UTF-16 string pointer into a `String`, returning `None` for
/// null pointers or empty strings.
///
/// # Safety
/// When `ptr` is non-null, it must point to a readable NUL-terminated UTF-16 string in the current
/// process address space (bounded by `max_chars` code units before NUL).
pub(super) unsafe fn decode_utf16_ptr_bounded(ptr: *const u16, max_chars: usize) -> Option<String> {
    if ptr.is_null() || max_chars == 0 {
        return None;
    }
    let mut len = 0usize;
    while len < max_chars {
        // SAFETY: Caller guarantees `ptr` is readable up to the terminating NUL within `max_chars`.
        let ch = unsafe { *ptr.add(len) };
        if ch == 0 {
            break;
        }
        len += 1;
    }
    if len == 0 {
        return None;
    }
    // SAFETY: `len` code units starting at `ptr` were verified readable and non-NUL above.
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    Some(decode_utf16_nul_truncated(slice))
}

pub(super) fn decode_drop_files(hwnd: HWND, hdrop: HDROP) -> DockDropFilesEvent {
    let _finish = HdropFinishGuard(hdrop);
    let mut pt = POINT::default();
    unsafe {
        let _ = DragQueryPoint(hdrop, &mut pt);
    }
    let scale = get_hwnd_dpi_scale(hwnd.0 as isize).max(0.5);
    let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
    let mut paths = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let len = unsafe { DragQueryFileW(hdrop, idx, None) };
        if len == 0 {
            continue;
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let written = unsafe { DragQueryFileW(hdrop, idx, Some(&mut buf)) };
        if written > 0 {
            let valid_len = (written as usize).min(buf.len());
            let s = decode_utf16_nul_truncated(&buf[..valid_len]);
            if !s.is_empty() {
                paths.push(PathBuf::from(s));
            }
        }
    }
    DockDropFilesEvent {
        paths,
        client_x_px: pt.x,
        client_y_px: pt.y,
        client_x_dip: pt.x as f32 / scale,
        client_y_dip: pt.y as f32 / scale,
        dpi_scale: scale,
    }
}

#[inline]
pub(super) fn exceeds_drag_threshold(dx: i32, dy: i32, scale: f32) -> bool {
    let safe_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let dx_dip = (dx as f32).abs() / safe_scale;
    let dy_dip = (dy as f32).abs() / safe_scale;
    dx_dip > DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP || dy_dip > DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP
}

/// Win32 `SUBCLASSPROC` callback handling `WM_NCHITTEST`, Dock pointer/long-press tracking,
/// `WM_DROPFILES`, and `WM_NCDESTROY`.
unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    match umsg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => {
            if dw_ref_data != 0 {
                // SAFETY: `dw_ref_data` is a live `Arc::into_raw` pointer owned by this subclass
                // until `RemoveWindowSubclass` completes.
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                if state.regions.is_click_through_all() {
                    if state.pointer_drag_capturing.swap(false, Ordering::AcqRel) {
                        release_capture_if_held(hwnd, true);
                        state.emit_drag_cancel(DockDragCaptureCancelReason::CancelMode);
                    }
                    state.tracking_mouse_leave.store(false, Ordering::Release);
                    if state.dock_hovered.swap(false, Ordering::AcqRel) {
                        state.pointer_dirty.store(true, Ordering::Release);
                        state.emit(DockSurfaceEvent::PointerLeave);
                        if state.vsync_hover_sampling.load(Ordering::Acquire)
                            && !state.state_update_pending.load(Ordering::Acquire)
                        {
                            let _ = post_wm_app_state_updated(
                                hwnd.0 as isize,
                                &state.state_update_pending,
                            );
                        }
                    }
                    return LRESULT(HTTRANSPARENT as isize);
                }
                let (sx, sy) = decode_lparam_screen_xy(lparam.0);
                let mut pt = POINT { x: sx, y: sy };
                // SAFETY: `hwnd` is the active window receiving `WM_NCHITTEST`; `pt` is valid.
                if unsafe { ScreenToClient(hwnd, &mut pt).as_bool() } {
                    return if state.regions.contains_point(pt.x, pt.y) {
                        LRESULT(HTCLIENT as isize)
                    } else {
                        if !state.pointer_drag_capturing.load(Ordering::Acquire)
                            && state.dock_hovered.swap(false, Ordering::AcqRel)
                        {
                            state.pointer_dirty.store(true, Ordering::Release);
                            state.emit(DockSurfaceEvent::PointerLeave);
                            if state.vsync_hover_sampling.load(Ordering::Acquire)
                                && !state.state_update_pending.load(Ordering::Acquire)
                            {
                                let _ = post_wm_app_state_updated(
                                    hwnd.0 as isize,
                                    &state.state_update_pending,
                                );
                            }
                        }
                        LRESULT(HTTRANSPARENT as isize)
                    };
                }
                if !state.pointer_drag_capturing.load(Ordering::Acquire)
                    && state.dock_hovered.swap(false, Ordering::AcqRel)
                {
                    state.pointer_dirty.store(true, Ordering::Release);
                    state.emit(DockSurfaceEvent::PointerLeave);
                    if state.vsync_hover_sampling.load(Ordering::Acquire)
                        && !state.state_update_pending.load(Ordering::Acquire)
                    {
                        let _ = post_wm_app_state_updated(
                            hwnd.0 as isize,
                            &state.state_update_pending,
                        );
                    }
                }
            }
            LRESULT(HTTRANSPARENT as isize)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let mut sync_winit_pos = false;
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                state.has_active_press.store(true, Ordering::Release);
                sync_winit_pos = state.vsync_hover_sampling.load(Ordering::Acquire);
                let (cx, cy) = decode_lparam_screen_xy(lparam.0);
                let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
                let scale = state.cached_dpi_scale(hwnd);
                let modifiers = modifiers_from_mouse_wparam(wparam.0);
                let timestamp_ms = state.elapsed_ms();
                if state.long_press_enabled.load(Ordering::Acquire) {
                    if let Ok(mut guard) = state.active_press.lock() {
                        *guard = Some(DockPressState {
                            down_client_px: (cx, cy),
                            down_physical_cursor_px: sync_cursor_screen_point(),
                            down_at: Instant::now(),
                            modifiers,
                            moved_beyond_threshold: false,
                            long_press_fired: false,
                        });
                    }
                    unsafe {
                        let _ = SetTimer(
                            Some(hwnd),
                            DOCK_LONG_PRESS_TIMER_ID,
                            DOCK_LONG_PRESS_MS,
                            None,
                        );
                    }
                }
                state.emit(DockSurfaceEvent::PointerDown {
                    client_x_px: cx,
                    client_y_px: cy,
                    client_x_dip: cx as f32 / scale,
                    client_y_dip: cy as f32 / scale,
                    screen_x: sx,
                    screen_y: sy,
                    modifiers,
                    timestamp_ms,
                });
            }
            if sync_winit_pos {
                // Ensure winit/Rune's cached pointer position matches the click coordinate when
                // passive hover `WM_MOUSEMOVE` storms were absorbed by the VSync fast path.
                unsafe {
                    let _ = DefSubclassProc(hwnd, WM_MOUSEMOVE, wparam, lparam);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_MOUSEMOVE => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                let left_down = (wparam.0 & MK_LBUTTON_MASK) != 0;
                if state.vsync_hover_sampling.load(Ordering::Acquire)
                    && !left_down
                    && !state.regions.is_click_through_all()
                    && !state.pointer_drag_capturing.load(Ordering::Acquire)
                    && !state.has_active_press.load(Ordering::Acquire)
                {
                    // Lock-free, zero-PeekMessageW <0.02 ms VSync hover fast path: mark dirty and
                    // request a single coalesced next-frame wakeup; the display tick samples latest
                    // `GetCursorPos` + `ScreenToClient` once per VSync instead of blocking on
                    // 500–1000 Hz mouse bursts.
                    state.dock_hovered.store(true, Ordering::Release);
                    arm_mouse_leave_tracking(hwnd, state);
                    state.pointer_dirty.store(true, Ordering::Release);
                    if !state.anim_timer_active.load(Ordering::Acquire)
                        && !state.state_update_pending.load(Ordering::Acquire)
                    {
                        let _ = post_wm_app_state_updated(
                            hwnd.0 as isize,
                            &state.state_update_pending,
                        );
                    }
                    return LRESULT(0);
                }
            }
            let mut latest_wparam = wparam;
            let mut latest_lparam = lparam;
            let mut peeked = MSG::default();
            while unsafe {
                PeekMessageW(&mut peeked, Some(hwnd), WM_MOUSEMOVE, WM_MOUSEMOVE, PM_REMOVE)
                    .as_bool()
            } {
                latest_wparam = peeked.wParam;
                latest_lparam = peeked.lParam;
            }
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                if state.regions.is_click_through_all() {
                    if state.pointer_drag_capturing.swap(false, Ordering::AcqRel) {
                        release_capture_if_held(hwnd, true);
                        state.emit_drag_cancel(DockDragCaptureCancelReason::CancelMode);
                    }
                    state.tracking_mouse_leave.store(false, Ordering::Release);
                    if state.dock_hovered.swap(false, Ordering::AcqRel) {
                        state.pointer_dirty.store(true, Ordering::Release);
                        state.emit(DockSurfaceEvent::PointerLeave);
                    }
                    return unsafe { DefSubclassProc(hwnd, umsg, latest_wparam, latest_lparam) };
                }

                let drag_capturing = state.pointer_drag_capturing.load(Ordering::Acquire);
                let active_press = state.has_active_press.load(Ordering::Acquire);
                if !drag_capturing {
                    state.dock_hovered.store(true, Ordering::Release);
                    arm_mouse_leave_tracking(hwnd, state);
                }
                let (cx, cy) = decode_lparam_screen_xy(latest_lparam.0);
                let scale = state.cached_dpi_scale(hwnd);
                let mut cancel_timer = false;
                if active_press
                    && let Ok(mut guard) = state.active_press.lock()
                    && let Some(press) = guard.as_mut()
                    && !press.moved_beyond_threshold
                    && exceeds_drag_threshold(
                        cx - press.down_client_px.0,
                        cy - press.down_client_px.1,
                        scale,
                    )
                {
                    press.moved_beyond_threshold = true;
                    cancel_timer = true;
                }
                if cancel_timer {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
                    }
                }
                let has_hook = state
                    .on_event
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .is_some();
                if has_hook {
                    let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
                    let modifiers = modifiers_from_mouse_wparam(latest_wparam.0);
                    state.emit(DockSurfaceEvent::PointerMove {
                        client_x_px: cx,
                        client_y_px: cy,
                        client_x_dip: cx as f32 / scale,
                        client_y_dip: cy as f32 / scale,
                        screen_x: sx,
                        screen_y: sy,
                        modifiers,
                    });
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, latest_wparam, latest_lparam) }
        }
        WM_MOUSELEAVE_MSG => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                state.tracking_mouse_leave.store(false, Ordering::Release);
                if !state.pointer_drag_capturing.load(Ordering::Acquire) {
                    state.dock_hovered.store(false, Ordering::Release);
                    state.pointer_dirty.store(true, Ordering::Release);
                    state.emit(DockSurfaceEvent::PointerLeave);
                    if state.vsync_hover_sampling.load(Ordering::Acquire)
                        && !state.state_update_pending.load(Ordering::Acquire)
                    {
                        let _ = post_wm_app_state_updated(
                            hwnd.0 as isize,
                            &state.state_update_pending,
                        );
                    }
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_LBUTTONUP => {
            let mut sync_winit_pos = false;
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                state.has_active_press.store(false, Ordering::Release);
                sync_winit_pos = state.vsync_hover_sampling.load(Ordering::Acquire);
                unsafe {
                    let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
                }
                // Unconditionally release drag capture BEFORE emitting PointerUp so Win32's
                // synchronous `WM_CAPTURECHANGED` does not emit a spurious cancel notification
                // and downstream handlers never observe stuck mouse capture.
                let was_drag_capturing = state
                    .pointer_drag_capturing
                    .swap(false, Ordering::AcqRel);
                if was_drag_capturing {
                    release_capture_if_held(hwnd, true);
                }
                let press = state
                    .active_press
                    .lock()
                    .ok()
                    .and_then(|mut guard| guard.take());
                let (cx, cy) = decode_lparam_screen_xy(lparam.0);
                let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
                let scale = state.cached_dpi_scale(hwnd);
                let modifiers = modifiers_from_mouse_wparam(wparam.0);
                let (held_ms, dragged) = match press {
                    Some(p) => (
                        p.down_at.elapsed().as_millis() as u64,
                        was_drag_capturing
                            || p.moved_beyond_threshold
                            || exceeds_drag_threshold(
                                cx - p.down_client_px.0,
                                cy - p.down_client_px.1,
                                scale,
                            ),
                    ),
                    None => (0, was_drag_capturing),
                };
                state.emit(DockSurfaceEvent::PointerUp {
                    client_x_px: cx,
                    client_y_px: cy,
                    client_x_dip: cx as f32 / scale,
                    client_y_dip: cy as f32 / scale,
                    screen_x: sx,
                    screen_y: sy,
                    modifiers,
                    held_ms,
                    dragged,
                });
                if was_drag_capturing {
                    reconcile_hover_after_capture_end(hwnd, state, Some((cx, cy)));
                }
            }
            if sync_winit_pos {
                unsafe {
                    let _ = DefSubclassProc(hwnd, WM_MOUSEMOVE, wparam, lparam);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP => {
            let mut sync_winit_pos = false;
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                sync_winit_pos = state.vsync_hover_sampling.load(Ordering::Acquire);
                if matches!(umsg, WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
                    state.has_active_press.store(false, Ordering::Release);
                    unsafe {
                        let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
                    }
                    if let Ok(mut guard) = state.active_press.lock() {
                        *guard = None;
                    }
                }
            }
            if sync_winit_pos {
                unsafe {
                    let _ = DefSubclassProc(hwnd, WM_MOUSEMOVE, wparam, lparam);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_CAPTURECHANGED => {
            // Ignore synchronous self-capture notifications (`lParam == hwnd`), e.g. when winit
            // and `ClickThroughSubclass` both call `SetCapture(hwnd)` on the same Dock HWND.
            if lparam.0 == hwnd.0 as isize {
                return unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
            }
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                state.has_active_press.store(false, Ordering::Release);
                unsafe {
                    let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
                }
                if let Ok(mut guard) = state.active_press.lock() {
                    *guard = None;
                }
                let was_capturing = state
                    .pointer_drag_capturing
                    .swap(false, Ordering::AcqRel);
                // In real Win32 external capture loss, `GetCapture()` is already the new window so
                // this check is false; for synthetic `WM_CAPTURECHANGED(0, 0)` it guarantees no
                // leftover thread capture remains bound to `hwnd`.
                release_capture_if_held(hwnd, false);
                if was_capturing {
                    state.emit_drag_cancel(DockDragCaptureCancelReason::CaptureChanged);
                    reconcile_hover_after_capture_end(hwnd, state, None);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_CANCELMODE => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                state.has_active_press.store(false, Ordering::Release);
                unsafe {
                    let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
                }
                if let Ok(mut guard) = state.active_press.lock() {
                    *guard = None;
                }
                let was_capturing = state
                    .pointer_drag_capturing
                    .swap(false, Ordering::AcqRel);
                release_capture_if_held(hwnd, false);
                if was_capturing {
                    state.emit_drag_cancel(DockDragCaptureCancelReason::CancelMode);
                    reconcile_hover_after_capture_end(hwnd, state, None);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_TIMER if wparam.0 == DOCK_LONG_PRESS_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
            }
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                let scale = get_hwnd_dpi_scale(hwnd.0 as isize).max(0.5);
                let event_payload = if let Ok(mut guard) = state.active_press.lock()
                    && let Some(press) = guard.as_mut()
                    && !press.moved_beyond_threshold
                    && !press.long_press_fired
                {
                    let physical_drifted = press
                        .down_physical_cursor_px
                        .zip(sync_cursor_screen_point())
                        .is_some_and(|((dsx, dsy), (csx, csy))| {
                            exceeds_drag_threshold(csx - dsx, csy - dsy, scale)
                        });
                    if physical_drifted {
                        press.moved_beyond_threshold = true;
                        None
                    } else {
                        press.long_press_fired = true;
                        let (cx, cy) = press.down_client_px;
                        let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
                        let held_ms = press
                            .down_at
                            .elapsed()
                            .as_millis()
                            .max(u128::from(DOCK_LONG_PRESS_MS))
                            as u64;
                        Some(DockSurfaceEvent::LongPress {
                            client_x_px: cx,
                            client_y_px: cy,
                            client_x_dip: cx as f32 / scale,
                            client_y_dip: cy as f32 / scale,
                            screen_x: sx,
                            screen_y: sy,
                            modifiers: press.modifiers,
                            held_ms,
                        })
                    }
                } else {
                    None
                };
                if let Some(ev) = event_payload {
                    state.emit(ev);
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == DOCK_ANIM_TIMER_ID => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                state.emit(DockSurfaceEvent::AnimTick);
            }
            LRESULT(0)
        }
        WM_APP_STATE_UPDATED => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                state.state_update_pending.store(false, Ordering::Release);
                state.emit(DockSurfaceEvent::StateUpdated);
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            if dw_ref_data != 0 && wparam.0 != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                let drop_ev = decode_drop_files(hwnd, HDROP(wparam.0 as *mut _));
                state.emit(DockSurfaceEvent::DropFiles(drop_ev));
                return LRESULT(0);
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_PAINT => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
                    || state.is_repositioning_hwnd.load(Ordering::Acquire);
                if repositioning || state.paint_suppressed.load(Ordering::Acquire) {
                    validate_and_complete_paint(hwnd);
                    return LRESULT(0);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_WINDOWPOSCHANGED => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
                    || state.is_repositioning_hwnd.load(Ordering::Acquire);
                if repositioning {
                    if !is_applying_dpi_sync(hwnd.0 as isize) {
                        let geom = decode_wm_windowpos(lparam);
                        state.pending_dpi.record_geometry_change(geom.pos_px, geom.size_px);
                        let _ =
                            post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
                    }
                    return LRESULT(0);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_SIZE => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
                    || state.is_repositioning_hwnd.load(Ordering::Acquire);
                if repositioning {
                    if !is_applying_dpi_sync(hwnd.0 as isize) {
                        let w = (lparam.0 & 0xFFFF) as u16 as i32;
                        let h = ((lparam.0 >> 16) & 0xFFFF) as u16 as i32;
                        state.pending_dpi.record_geometry_change(None, Some((w, h)));
                        let _ =
                            post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
                    }
                    return LRESULT(0);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_MOVE => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
                    || state.is_repositioning_hwnd.load(Ordering::Acquire);
                if repositioning {
                    if !is_applying_dpi_sync(hwnd.0 as isize) {
                        let (x, y) = decode_lparam_screen_xy(lparam.0);
                        state.pending_dpi.record_geometry_change(Some((x, y)), None);
                        let _ =
                            post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
                    }
                    return LRESULT(0);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_DPICHANGED => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                let pending = decode_wm_dpichanged(wparam, lparam);
                let live_scale = if pending.dpi_x > 0 || pending.dpi_y > 0 {
                    pending.dpi_scale()
                } else {
                    get_hwnd_dpi_scale(hwnd.0 as isize).max(0.5)
                };
                state.update_cached_dpi_scale(live_scale);
                let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
                    || state.is_repositioning_hwnd.load(Ordering::Acquire);
                if repositioning {
                    // Record lock-free dirty slot and swallow synchronous WM_DPICHANGED while
                    // cross-monitor SetWindowPos is in flight, blocking winit/Windows bounce-back
                    // SetWindowPos ping-pong across x = 0.
                    state.pending_dpi.record_dpi_change(pending);
                    let _ = post_wm_app_state_updated(hwnd.0 as isize, &state.state_update_pending);
                    return LRESULT(0);
                }
                if is_applying_dpi_sync(hwnd.0 as isize) {
                    return unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
                }
                state.pending_dpi.record_dpi_change(pending);
                let r = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
                state.try_emit_display_change(DisplayChangeKind::DpiChanged);
                return r;
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_DISPLAYCHANGE => {
            let r = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                state.try_emit_display_change(DisplayChangeKind::DisplayChange);
            }
            r
        }
        WM_NCDESTROY => {
            // SAFETY: Cleanly uninstall this subclass before the HWND disappears.
            unsafe {
                let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
                let _ = KillTimer(Some(hwnd), DOCK_ANIM_TIMER_ID);
                let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), uid_subclass);
            }
            if dw_ref_data != 0 {
                // SAFETY: `dw_ref_data` was produced by `Arc::into_raw` in `install`.
                let state_ptr = dw_ref_data as *const SubclassState;
                let (was_capturing, cancel_cb) = unsafe {
                    (*state_ptr).has_active_press.store(false, Ordering::Release);
                    let was = (*state_ptr)
                        .pointer_drag_capturing
                        .swap(false, Ordering::AcqRel);
                    let cb = (*state_ptr).take_drag_cancel_hook();
                    (*state_ptr).clear_hooks();
                    (*state_ptr).anim_timer_active.store(false, Ordering::Release);
                    if let Ok(mut guard) = (*state_ptr).anim_timer_period.lock() {
                        *guard = None;
                    }
                    if (*state_ptr).file_drop_enabled.load(Ordering::Acquire) {
                        DragAcceptFiles(hwnd, false);
                    }
                    (was, cb)
                };
                release_capture_if_held(hwnd, was_capturing);
                if was_capturing && let Some(cb) = cancel_cb {
                    cb(DockDragCaptureCancelReason::Teardown);
                }
                let already_detached = unsafe { (*state_ptr).detached.swap(true, Ordering::AcqRel) };
                if !already_detached {
                    // SAFETY: `detached` transitioned `false -> true` exactly once.
                    unsafe {
                        drop(Arc::from_raw(state_ptr));
                    }
                }
            }
            // SAFETY: Forward `WM_NCDESTROY` down the subclass chain.
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        _ => {
            // SAFETY: Forward all other messages untouched.
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
    }
}

