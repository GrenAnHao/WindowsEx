//! [`ClickThroughSubclass`] RAII wrapper and thin [`subclass_proc`] dispatcher.

use std::mem::ManuallyDrop;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{
    DefSubclassProc, DragAcceptFiles, RemoveWindowSubclass, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, KillTimer, MA_NOACTIVATE, PostMessageW, SetTimer, WM_CANCELMODE, WM_CAPTURECHANGED,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DROPFILES, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOVE, WM_NCDESTROY,
    WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SIZE, WM_TIMER,
    WM_WINDOWPOSCHANGED,
};

use crate::timer::HighResTimerPeriodGuard;
use crate::window_style::{get_hwnd_dpi_scale, subclass_detach_msg};
use crate::{CompositorError, Result};

use super::super::geometry::{InteractiveHitRegions, RectPx};
use super::super::guards::{
    DOCK_ANIM_TIMER_ID, DOCK_ANIM_TIMER_INTERVAL_MS, DOCK_LONG_PRESS_TIMER_ID, NEXT_SUBCLASS_ID,
    PendingDpiReposition, PendingDpiSlot, PendingGeometryChange, WM_APP_STATE_UPDATED,
    WM_MOUSELEAVE_MSG, is_repositioning_hwnd, post_wm_app_state_updated,
};
use super::super::menu_surface::DisplayChangeHook;
use super::capture::{
    DockDragCaptureHandle, begin_pointer_drag_capture_inner, cancel_long_press_inner,
    end_pointer_drag_capture_inner, release_capture_if_held,
};
use super::events::{DockDragCancelHook, DockDragCaptureCancelReason, DockSurfaceEventHook};
use super::handlers::{
    handle_anim_timer, handle_cancel_mode, handle_capture_changed, handle_displaychange,
    handle_dpichanged, handle_drop_files, handle_left_button_down, handle_left_button_up,
    handle_long_press_timer, handle_mouse_leave, handle_mouse_move, handle_move, handle_ncdestroy,
    handle_nchittest, handle_other_mouse_button, handle_paint, handle_size, handle_state_updated,
    handle_windowposchanged,
};
use super::state::SubclassState;

/// RAII guard for an installed `comctl32` `WM_NCHITTEST` click-through subclass.
///
/// Automatically detaches on `WM_NCDESTROY` (reclaiming the `Arc` state without leaking) and also
/// detaches cleanly on `Drop` if the window is still alive.
pub struct ClickThroughSubclass {
    hwnd: HWND,
    owner_tid: u32,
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
            owner_tid: unsafe { GetCurrentThreadId() },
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
    /// Prefer [`super::super::guards::RepositionGuard::enter`] or [`crate::reposition_window_px_atomic`] for automatic
    /// RAII scoping; this method is provided for callers that hold the flag explicitly.
    #[inline]
    pub fn set_repositioning_hwnd(&self, repositioning: bool) {
        self.state
            .is_repositioning_hwnd
            .store(repositioning, Ordering::Release);
    }

    /// Returns `true` if either [`super::super::guards::RepositionGuard`] or [`Self::set_repositioning_hwnd`] is active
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
        let cur_tid = unsafe { GetCurrentThreadId() };
        let on_owner = cur_tid == self.owner_tid;
        let was_capturing = self
            .state
            .pointer_drag_capturing
            .swap(false, Ordering::AcqRel);
        let cancel_cb = self.state.take_drag_cancel_hook();
        self.state.clear_hooks();
        if on_owner {
            release_capture_if_held(self.hwnd, was_capturing);
        }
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
        let alive = unsafe { IsWindow(Some(self.hwnd)).as_bool() };
        if alive && !on_owner {
            let detach_msg = subclass_detach_msg();
            if detach_msg != 0
                && unsafe {
                    PostMessageW(
                        Some(self.hwnd),
                        detach_msg,
                        WPARAM(self.subclass_id),
                        LPARAM(0),
                    )
                }
                .is_ok()
            {
                return;
            }
            if unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
                return;
            }
        }
        let removed = if alive {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), DOCK_LONG_PRESS_TIMER_ID);
                let _ = KillTimer(Some(self.hwnd), DOCK_ANIM_TIMER_ID);
                if self.state.file_drop_enabled.load(Ordering::Acquire) {
                    DragAcceptFiles(self.hwnd, false);
                }
                RemoveWindowSubclass(self.hwnd, Some(subclass_proc), self.subclass_id).as_bool()
            }
        } else {
            true
        };

        if removed && !self.state.detached.swap(true, Ordering::AcqRel) {
            unsafe {
                drop(Arc::from_raw(self.raw_ref_ptr));
            }
        }
    }
}

/// Win32 `SUBCLASSPROC` callback handling `WM_NCHITTEST`, Dock pointer/long-press tracking,
/// `WM_DROPFILES`, and `WM_NCDESTROY`.
pub(super) unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    catch_unwind(AssertUnwindSafe(|| {
        let _keepalive = (dw_ref_data != 0).then(|| {
            let borrowed = ManuallyDrop::new(unsafe {
                Arc::from_raw(dw_ref_data as *const SubclassState)
            });
            Arc::clone(&borrowed)
        });
        let detach_msg = subclass_detach_msg();
        if detach_msg != 0 && umsg == detach_msg && wparam.0 == uid_subclass {
            unsafe {
                let _ = KillTimer(Some(hwnd), DOCK_LONG_PRESS_TIMER_ID);
                let _ = KillTimer(Some(hwnd), DOCK_ANIM_TIMER_ID);
                if let Some(ref st) = _keepalive
                    && st.file_drop_enabled.load(Ordering::Acquire)
                {
                    DragAcceptFiles(hwnd, false);
                }
                let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), uid_subclass);
            }
            if dw_ref_data != 0 {
                let ptr = dw_ref_data as *const SubclassState;
                if !unsafe { (*ptr).detached.swap(true, Ordering::AcqRel) } {
                    unsafe {
                        drop(Arc::from_raw(ptr));
                    }
                }
            }
            return LRESULT(0);
        }
        unsafe { subclass_proc_inner(hwnd, umsg, wparam, lparam, uid_subclass, dw_ref_data) }
    }))
    .unwrap_or(LRESULT(0))
}

unsafe fn subclass_proc_inner(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    match umsg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => handle_nchittest(hwnd, lparam, dw_ref_data),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            handle_left_button_down(hwnd, umsg, wparam, lparam, dw_ref_data)
        }
        WM_MOUSEMOVE => handle_mouse_move(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_MOUSELEAVE_MSG => handle_mouse_leave(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_LBUTTONUP => handle_left_button_up(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            handle_other_mouse_button(hwnd, umsg, wparam, lparam, dw_ref_data, true)
        }
        WM_RBUTTONUP | WM_MBUTTONUP => {
            handle_other_mouse_button(hwnd, umsg, wparam, lparam, dw_ref_data, false)
        }
        WM_CAPTURECHANGED => handle_capture_changed(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_CANCELMODE => handle_cancel_mode(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_TIMER if wparam.0 == DOCK_LONG_PRESS_TIMER_ID => {
            handle_long_press_timer(hwnd, dw_ref_data)
        }
        WM_TIMER if wparam.0 == DOCK_ANIM_TIMER_ID => handle_anim_timer(dw_ref_data),
        WM_APP_STATE_UPDATED => handle_state_updated(dw_ref_data),
        WM_DROPFILES => handle_drop_files(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_PAINT => handle_paint(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_WINDOWPOSCHANGED => handle_windowposchanged(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_SIZE => handle_size(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_MOVE => handle_move(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_DPICHANGED => handle_dpichanged(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_DISPLAYCHANGE => handle_displaychange(hwnd, umsg, wparam, lparam, dw_ref_data),
        WM_NCDESTROY => handle_ncdestroy(hwnd, umsg, wparam, lparam, uid_subclass, dw_ref_data),
        _ => {
            // SAFETY: Forward all other messages untouched.
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
    }
}
