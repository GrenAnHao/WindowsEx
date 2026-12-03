//! Zero-lag `WM_NCHITTEST` air click-through via `comctl32` `SetWindowSubclass`.
//!
//! Full-width transparent Dock windows reserve vertical headroom above the floating Dock pill
//! for spring magnification and hover tooltips. Without custom hit-testing, the empty transparent
//! "air" above and beside the pill would intercept clicks meant for underlying desktop windows.
//!
//! [`ClickThroughSubclass`] intercepts `WM_NCHITTEST` directly on the UI thread, converts screen
//! coordinates to client coordinates via `ScreenToClient`, and immediately returns
//! `HTTRANSPARENT` (`-1`) whenever the cursor lies outside [`InteractiveHitRegions`].

use std::fmt;
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, TryLockError};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, EndPaint, PAINTSTRUCT, ScreenToClient, ValidateRect,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
    RIDEV_INPUTSINK, RIM_TYPEMOUSE, RegisterRawInputDevices,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE,
    TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_CONTROL, VK_LBUTTON, VK_LMENU, VK_MENU,
    VK_RBUTTON, VK_RMENU, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, HDROP,
    RemoveWindowSubclass, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, GCL_STYLE, GetClassLongPtrW, GetClientRect, GetCursorPos,
    GetWindowThreadProcessId, HTCLIENT, HTTRANSPARENT, IsWindow, KillTimer, MA_NOACTIVATE, MSG,
    PM_REMOVE, PeekMessageW, PostMessageW, SPI_GETCLIENTAREAANIMATION, SPI_SETANIMATION,
    SPI_SETCLIENTAREAANIMATION, SPI_SETUIEFFECTS, SPI_SETWORKAREA, SWP_NOMOVE, SWP_NOSIZE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetClassLongPtrW, SetTimer, SystemParametersInfoW, WINDOWPOS, WM_CANCELMODE, WM_CAPTURECHANGED,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DROPFILES, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_MOVE,
    WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_SIZE,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WM_WINDOWPOSCHANGED,
};

const WM_INPUT_MSG: u32 = 0x00FF;
const RAW_MOUSE_MOVE_ABSOLUTE_FLAG: u16 = 0x0001;

const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const MK_LBUTTON_MASK: usize = 0x0001;
const MK_RBUTTON_MASK: usize = 0x0002;
const MK_SHIFT_MASK: usize = 0x0004;
const MK_CONTROL_MASK: usize = 0x0008;

/// Application message posted via `PostMessageW` (coalesced via an [`AtomicBool`] latch) to
/// wake the `MenuBar` or `Dock` UI message loop immediately after background state updates.
///
/// Distinct from `popover.rs`'s private thread messages (`WM_APP + 0x41..=0x43`).
pub const WM_APP_STATE_UPDATED: u32 = 0x8000 + 0x51;

/// Win32 timer ID used by [`ClickThroughSubclass`] for Dock 120 Hz spring animation frames.
pub const DOCK_ANIM_TIMER_ID: usize = 0x4441_4E4D;

/// Interval (ms) for [`DOCK_ANIM_TIMER_ID`] (`8ms` ≈ 125 Hz) while Dock animations are active.
pub const DOCK_ANIM_TIMER_INTERVAL_MS: u32 = 8;

/// Coalesces and posts [`WM_APP_STATE_UPDATED`] to `hwnd` using `pending_latch`.
///
/// Atomically transitions `pending_latch` from `false -> true` and calls `PostMessageW`. If
/// `pending_latch` was already `true`, or `hwnd` is invalid, or `PostMessageW` fails (restoring
/// `pending_latch` to `false`), returns `false`.
pub fn post_wm_app_state_updated(hwnd: isize, pending_latch: &AtomicBool) -> bool {
    if hwnd == 0 {
        return false;
    }
    let hwnd_win = HWND(hwnd as *mut _);
    // SAFETY: `IsWindow` safely validates any HWND value.
    if unsafe { !IsWindow(Some(hwnd_win)).as_bool() } {
        return false;
    }
    if pending_latch
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    // SAFETY: `hwnd_win` passed `IsWindow` validation; `PostMessageW` posts asynchronously
    // without blocking across threads.
    let ok = unsafe { PostMessageW(Some(hwnd_win), WM_APP_STATE_UPDATED, WPARAM(0), LPARAM(0)) }
        .is_ok();
    if !ok {
        pending_latch.store(false, Ordering::Release);
    }
    ok
}

/// Duration (ms) a user must hold left press on a Dock icon without dragging to trigger the
/// macOS-style Dock context menu.
pub const DOCK_LONG_PRESS_MS: u32 = 450;

/// Win32 timer ID used by [`ClickThroughSubclass`] for Dock 450ms long-press detection.
pub const DOCK_LONG_PRESS_TIMER_ID: usize = 0x444C_5054;

/// Maximum axis-aligned pointer movement (in DIPs) allowed during a Dock 450ms long-press before
/// `|dx| > 8.0 || |dy| > 8.0` classifies the gesture as a drag and cancels the long-press timer.
pub const DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP: f32 = 8.0;

use crate::window_style::{get_hwnd_dpi_scale, validate_hwnd};
use crate::{CompositorError, Result};

/// Unique monotonically increasing subclass ID generator (`"SHCT"` base).
static NEXT_SUBCLASS_ID: AtomicUsize = AtomicUsize::new(0x5348_4354);

// ---------------------------------------------------------------------------
// Lock-free cross-monitor reposition & DPI-sync reentrancy guards
// ---------------------------------------------------------------------------

const HWND_GUARD_SLOTS: usize = 32;

struct HwndGuardSlot {
    /// Even = inactive, odd = active. Writers mutate `hwnd` only while `generation` is even, so
    /// wait-free `wndproc` readers observe an exact ABA-free snapshot without taking any lock.
    generation: AtomicU64,
    hwnd: AtomicIsize,
    depth: AtomicU32,
}

impl HwndGuardSlot {
    const fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
            hwnd: AtomicIsize::new(0),
            depth: AtomicU32::new(0),
        }
    }
}

struct HwndGuardTable {
    writer_lock: AtomicBool,
    total_active: AtomicU32,
    overflow_active: AtomicU32,
    slots: [HwndGuardSlot; HWND_GUARD_SLOTS],
}

impl HwndGuardTable {
    const fn new() -> Self {
        Self {
            writer_lock: AtomicBool::new(false),
            total_active: AtomicU32::new(0),
            overflow_active: AtomicU32::new(0),
            slots: [const { HwndGuardSlot::new() }; HWND_GUARD_SLOTS],
        }
    }

    #[inline]
    fn lock_writers(&self) {
        while self
            .writer_lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            std::hint::spin_loop();
        }
    }

    #[inline]
    fn unlock_writers(&self) {
        self.writer_lock.store(false, Ordering::Release);
    }

    /// Enters a nested guard for `hwnd`. Returns `Some(slot_idx)` for slotted tracking or `None`
    /// if the overflow counter was incremented (only when >32 distinct HWNDs move simultaneously).
    fn enter(&self, hwnd: isize) -> Option<usize> {
        self.lock_writers();
        let mut chosen = None;
        for (idx, slot) in self.slots.iter().enumerate() {
            let g = slot.generation.load(Ordering::Relaxed);
            if (g & 1) == 1 && slot.hwnd.load(Ordering::Relaxed) == hwnd {
                slot.depth.fetch_add(1, Ordering::Relaxed);
                chosen = Some(idx);
                break;
            }
        }
        if chosen.is_none() {
            for (idx, slot) in self.slots.iter().enumerate() {
                let g = slot.generation.load(Ordering::Relaxed);
                if (g & 1) == 0 {
                    slot.hwnd.store(hwnd, Ordering::Release);
                    slot.depth.store(1, Ordering::Release);
                    slot.generation.store(g.wrapping_add(1), Ordering::Release);
                    chosen = Some(idx);
                    break;
                }
            }
        }
        if chosen.is_none() {
            self.overflow_active.fetch_add(1, Ordering::AcqRel);
        }
        self.total_active.fetch_add(1, Ordering::Release);
        self.unlock_writers();
        chosen
    }

    fn leave(&self, hwnd: isize, slot_idx: Option<usize>) {
        self.lock_writers();
        match slot_idx {
            Some(idx) => {
                let slot = &self.slots[idx];
                let g = slot.generation.load(Ordering::Relaxed);
                if (g & 1) == 1 && slot.hwnd.load(Ordering::Relaxed) == hwnd {
                    let prev = slot.depth.fetch_sub(1, Ordering::Relaxed);
                    if prev <= 1 {
                        // Mark inactive FIRST (`odd -> even`) before clearing `hwnd`.
                        slot.generation.store(g.wrapping_add(1), Ordering::Release);
                        slot.depth.store(0, Ordering::Release);
                        slot.hwnd.store(0, Ordering::Release);
                    }
                }
            }
            None => {
                let cur = self.overflow_active.load(Ordering::Relaxed);
                self.overflow_active
                    .store(cur.saturating_sub(1), Ordering::Release);
            }
        }
        let total = self.total_active.load(Ordering::Relaxed);
        self.total_active
            .store(total.saturating_sub(1), Ordering::Release);
        self.unlock_writers();
    }

    /// Wait-free, lock-free check safe to call directly from any Win32 `wndproc` / `SUBCLASSPROC`.
    #[inline]
    fn is_active(&self, hwnd: isize) -> bool {
        if hwnd == 0 || self.total_active.load(Ordering::Acquire) == 0 {
            return false;
        }
        for slot in &self.slots {
            let g1 = slot.generation.load(Ordering::Acquire);
            if (g1 & 1) == 0 {
                continue;
            }
            if slot.hwnd.load(Ordering::Acquire) == hwnd
                && slot.generation.load(Ordering::Acquire) == g1
            {
                return true;
            }
        }
        self.overflow_active.load(Ordering::Acquire) > 0
    }
}

static REPOSITION_GUARDS: HwndGuardTable = HwndGuardTable::new();
static DPI_SYNC_GUARDS: HwndGuardTable = HwndGuardTable::new();

/// RAII reentrancy guard wrapping cross-monitor `SetWindowPos` calls on a shell overlay `HWND`.
///
/// While active for `hwnd`, all `shell-compositor` subclasses (`ClickThroughSubclass`,
/// `MenuSurfaceSubclass`, `FocusDismissSubclass`, and `GpuGenieOverlay`) observe
/// [`is_repositioning_hwnd`] `== true` and:
/// 1. Suppress synchronous `WM_DPICHANGED` / `WM_WINDOWPOSCHANGED` / `WM_SIZE` / `WM_MOVE`
///    forwarding into winit/`DefSubclassProc` (preventing Win32/winit synchronous bounce-back
///    `SetWindowPos` ping-pong across `x = 0` dual-DPI boundaries);
/// 2. Record `(new_dpi, suggested_rect)` and geometry updates lock-free into [`PendingDpiSlot`]
///    so the main event loop reconciles scale and swapchain size cleanly on the next frame;
/// 3. Call `ValidateRect(Some(hwnd), None)` before returning `LRESULT(0)` on `WM_PAINT` so
///    Windows never spins at 100% CPU reposting unvalidated `WM_PAINT` messages during migration.
///
/// Nestable and panic-safe: dropping the guard always decrements the depth even on unwind.
#[derive(Debug)]
pub struct RepositionGuard {
    hwnd: isize,
    slot_idx: Option<usize>,
    active: bool,
}

impl RepositionGuard {
    /// Marks `hwnd` as actively repositioning until the returned [`RepositionGuard`] is dropped.
    /// Passing `hwnd == 0` returns a no-op guard.
    #[must_use = "dropping RepositionGuard immediately exits the reposition critical section"]
    pub fn enter(hwnd: isize) -> Self {
        if hwnd == 0 {
            return Self {
                hwnd: 0,
                slot_idx: None,
                active: false,
            };
        }
        let slot_idx = REPOSITION_GUARDS.enter(hwnd);
        Self {
            hwnd,
            slot_idx,
            active: true,
        }
    }

    /// Returns the raw `HWND` protected by this guard.
    #[inline]
    pub const fn hwnd(&self) -> isize {
        self.hwnd
    }
}

impl Drop for RepositionGuard {
    fn drop(&mut self) {
        if self.active {
            REPOSITION_GUARDS.leave(self.hwnd, self.slot_idx);
            self.active = false;
        }
    }
}

/// Returns `true` if `hwnd` is currently inside a [`RepositionGuard`] cross-monitor move/resize.
///
/// 100% lock-free and wait-free; safe to call inside any Win32 `wndproc` or `SUBCLASSPROC`.
#[inline]
pub fn is_repositioning_hwnd(hwnd: isize) -> bool {
    REPOSITION_GUARDS.is_active(hwnd)
}

/// Internal RAII guard active during explicit next-frame `sync_window_dpi_scale` /
/// `notify_window_geometry_sync` delivery so synthetic `WM_DPICHANGED` forwards straight to
/// winit without re-dirtying [`PendingDpiSlot`] or re-firing `on_display_change`.
pub(crate) struct DpiSyncGuard {
    hwnd: isize,
    slot_idx: Option<usize>,
    active: bool,
}

impl DpiSyncGuard {
    #[must_use]
    pub(crate) fn enter(hwnd: isize) -> Self {
        if hwnd == 0 {
            return Self {
                hwnd: 0,
                slot_idx: None,
                active: false,
            };
        }
        let slot_idx = DPI_SYNC_GUARDS.enter(hwnd);
        Self {
            hwnd,
            slot_idx,
            active: true,
        }
    }
}

impl Drop for DpiSyncGuard {
    fn drop(&mut self) {
        if self.active {
            DPI_SYNC_GUARDS.leave(self.hwnd, self.slot_idx);
            self.active = false;
        }
    }
}

#[inline]
pub(crate) fn is_applying_dpi_sync(hwnd: isize) -> bool {
    DPI_SYNC_GUARDS.is_active(hwnd)
}

/// Deferred `WM_DPICHANGED` payload captured lock-free inside Win32 subclasses so the main event
/// loop can reconcile DPI scale and surface geometry on the next clean frame without synchronous
/// `SetWindowPos` / `surface.configure` reentrancy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingDpiReposition {
    /// Effective horizontal DPI from `LOWORD(wParam)` (e.g. `96`, `144`, `192`).
    pub dpi_x: u32,
    /// Effective vertical DPI from `HIWORD(wParam)`.
    pub dpi_y: u32,
    /// Suggested physical screen rectangle from `WM_DPICHANGED` `lParam` (`*const RECT`), if any.
    pub suggested_rect: Option<RectPx>,
}

impl PendingDpiReposition {
    /// Returns the effective DPI scale factor (`dpi / 96.0`, clamped to `>= 0.5`).
    #[inline]
    pub fn dpi_scale(&self) -> f32 {
        let dpi = if self.dpi_x > 0 {
            self.dpi_x
        } else if self.dpi_y > 0 {
            self.dpi_y
        } else {
            96
        };
        (dpi as f32 / 96.0).max(0.5)
    }
}

/// Deferred `WM_WINDOWPOSCHANGED` / `WM_SIZE` / `WM_MOVE` geometry update captured lock-free while
/// a window is actively repositioning across monitors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PendingGeometryChange {
    /// Latest known physical position `(x, y)` in virtual desktop coordinates (signed, may be `< 0`).
    pub pos_px: Option<(i32, i32)>,
    /// Latest known physical window/client size `(width, height)`.
    pub size_px: Option<(i32, i32)>,
}

/// Lock-free dirty slot holding deferred `WM_DPICHANGED` and geometry updates recorded inside
/// `ClickThroughSubclass` and `MenuSurfaceSubclass`.
///
/// Readers (`take_pending_dpi_change`, `take_pending_geometry_change`) and writers inside `wndproc`
/// never acquire any `Mutex` or `RwLock` that could contend with the main event loop.
#[derive(Debug, Default)]
pub struct PendingDpiSlot {
    dpi_writer: AtomicBool,
    dpi_seq: AtomicU64,
    dpi_dirty: AtomicBool,
    dpi_x: AtomicU32,
    dpi_y: AtomicU32,
    has_suggested_rect: AtomicBool,
    rect_left: AtomicI32,
    rect_top: AtomicI32,
    rect_right: AtomicI32,
    rect_bottom: AtomicI32,

    geom_writer: AtomicBool,
    geom_seq: AtomicU64,
    geom_dirty: AtomicBool,
    has_pos: AtomicBool,
    pos_x: AtomicI32,
    pos_y: AtomicI32,
    has_size: AtomicBool,
    size_w: AtomicI32,
    size_h: AtomicI32,
}

impl PendingDpiSlot {
    /// Creates an empty [`PendingDpiSlot`].
    pub const fn new() -> Self {
        Self {
            dpi_writer: AtomicBool::new(false),
            dpi_seq: AtomicU64::new(0),
            dpi_dirty: AtomicBool::new(false),
            dpi_x: AtomicU32::new(0),
            dpi_y: AtomicU32::new(0),
            has_suggested_rect: AtomicBool::new(false),
            rect_left: AtomicI32::new(0),
            rect_top: AtomicI32::new(0),
            rect_right: AtomicI32::new(0),
            rect_bottom: AtomicI32::new(0),
            geom_writer: AtomicBool::new(false),
            geom_seq: AtomicU64::new(0),
            geom_dirty: AtomicBool::new(false),
            has_pos: AtomicBool::new(false),
            pos_x: AtomicI32::new(0),
            pos_y: AtomicI32::new(0),
            has_size: AtomicBool::new(false),
            size_w: AtomicI32::new(0),
            size_h: AtomicI32::new(0),
        }
    }

    /// Records a deferred `WM_DPICHANGED` payload (overwriting any older unread payload).
    pub fn record_dpi_change(&self, pending: PendingDpiReposition) {
        while self
            .dpi_writer
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            std::hint::spin_loop();
        }
        let s = self.dpi_seq.load(Ordering::Relaxed);
        self.dpi_seq.store(s.wrapping_add(1), Ordering::Release);
        self.dpi_x.store(pending.dpi_x, Ordering::Relaxed);
        self.dpi_y.store(pending.dpi_y, Ordering::Relaxed);
        match pending.suggested_rect {
            Some(r) => {
                self.rect_left.store(r.left, Ordering::Relaxed);
                self.rect_top.store(r.top, Ordering::Relaxed);
                self.rect_right.store(r.right, Ordering::Relaxed);
                self.rect_bottom.store(r.bottom, Ordering::Relaxed);
                self.has_suggested_rect.store(true, Ordering::Release);
            }
            None => {
                self.has_suggested_rect.store(false, Ordering::Release);
            }
        }
        self.dpi_dirty.store(true, Ordering::Release);
        self.dpi_seq.store(s.wrapping_add(2), Ordering::Release);
        self.dpi_writer.store(false, Ordering::Release);
    }

    /// Atomically takes and clears any pending `WM_DPICHANGED` payload for next-frame reconciliation.
    pub fn take_pending_dpi_change(&self) -> Option<PendingDpiReposition> {
        if !self.dpi_dirty.swap(false, Ordering::AcqRel) {
            return None;
        }
        for _ in 0..16 {
            let s1 = self.dpi_seq.load(Ordering::Acquire);
            if (s1 & 1) != 0 {
                std::hint::spin_loop();
                continue;
            }
            let dpi_x = self.dpi_x.load(Ordering::Relaxed);
            let dpi_y = self.dpi_y.load(Ordering::Relaxed);
            let suggested_rect = if self.has_suggested_rect.load(Ordering::Acquire) {
                Some(RectPx::new(
                    self.rect_left.load(Ordering::Relaxed),
                    self.rect_top.load(Ordering::Relaxed),
                    self.rect_right.load(Ordering::Relaxed),
                    self.rect_bottom.load(Ordering::Relaxed),
                ))
            } else {
                None
            };
            let s2 = self.dpi_seq.load(Ordering::Acquire);
            if s1 == s2 {
                return Some(PendingDpiReposition {
                    dpi_x,
                    dpi_y,
                    suggested_rect,
                });
            }
        }
        Some(PendingDpiReposition {
            dpi_x: self.dpi_x.load(Ordering::Relaxed),
            dpi_y: self.dpi_y.load(Ordering::Relaxed),
            suggested_rect: if self.has_suggested_rect.load(Ordering::Acquire) {
                Some(RectPx::new(
                    self.rect_left.load(Ordering::Relaxed),
                    self.rect_top.load(Ordering::Relaxed),
                    self.rect_right.load(Ordering::Relaxed),
                    self.rect_bottom.load(Ordering::Relaxed),
                ))
            } else {
                None
            },
        })
    }

    /// Returns `true` if an unconsumed `WM_DPICHANGED` payload is waiting in this slot.
    #[inline]
    pub fn has_pending_dpi_change(&self) -> bool {
        self.dpi_dirty.load(Ordering::Acquire)
    }

    /// Records a deferred `WM_WINDOWPOSCHANGED` / `WM_SIZE` / `WM_MOVE` geometry update, merging
    /// position and size if an unconsumed geometry update is already queued.
    pub fn record_geometry_change(&self, pos_px: Option<(i32, i32)>, size_px: Option<(i32, i32)>) {
        while self
            .geom_writer
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            std::hint::spin_loop();
        }
        let s = self.geom_seq.load(Ordering::Relaxed);
        self.geom_seq.store(s.wrapping_add(1), Ordering::Release);
        let already_dirty = self.geom_dirty.load(Ordering::Acquire);
        if !already_dirty {
            self.has_pos.store(false, Ordering::Relaxed);
            self.has_size.store(false, Ordering::Relaxed);
        }
        if let Some((x, y)) = pos_px {
            self.pos_x.store(x, Ordering::Relaxed);
            self.pos_y.store(y, Ordering::Relaxed);
            self.has_pos.store(true, Ordering::Release);
        }
        if let Some((w, h)) = size_px {
            self.size_w.store(w, Ordering::Relaxed);
            self.size_h.store(h, Ordering::Relaxed);
            self.has_size.store(true, Ordering::Release);
        }
        self.geom_dirty.store(true, Ordering::Release);
        self.geom_seq.store(s.wrapping_add(2), Ordering::Release);
        self.geom_writer.store(false, Ordering::Release);
    }

    /// Atomically takes and clears any pending geometry update captured during repositioning.
    pub fn take_pending_geometry_change(&self) -> Option<PendingGeometryChange> {
        if !self.geom_dirty.swap(false, Ordering::AcqRel) {
            return None;
        }
        for _ in 0..16 {
            let s1 = self.geom_seq.load(Ordering::Acquire);
            if (s1 & 1) != 0 {
                std::hint::spin_loop();
                continue;
            }
            let pos_px = if self.has_pos.load(Ordering::Acquire) {
                Some((
                    self.pos_x.load(Ordering::Relaxed),
                    self.pos_y.load(Ordering::Relaxed),
                ))
            } else {
                None
            };
            let size_px = if self.has_size.load(Ordering::Acquire) {
                Some((
                    self.size_w.load(Ordering::Relaxed),
                    self.size_h.load(Ordering::Relaxed),
                ))
            } else {
                None
            };
            let s2 = self.geom_seq.load(Ordering::Acquire);
            if s1 == s2 {
                return Some(PendingGeometryChange { pos_px, size_px });
            }
        }
        Some(PendingGeometryChange {
            pos_px: if self.has_pos.load(Ordering::Acquire) {
                Some((
                    self.pos_x.load(Ordering::Relaxed),
                    self.pos_y.load(Ordering::Relaxed),
                ))
            } else {
                None
            },
            size_px: if self.has_size.load(Ordering::Acquire) {
                Some((
                    self.size_w.load(Ordering::Relaxed),
                    self.size_h.load(Ordering::Relaxed),
                ))
            } else {
                None
            },
        })
    }

    /// Returns `true` if an unconsumed geometry update is waiting in this slot.
    #[inline]
    pub fn has_pending_geometry_change(&self) -> bool {
        self.geom_dirty.load(Ordering::Acquire)
    }
}

#[derive(Debug, Default)]
struct AtomicOptionalRectPx {
    writer: AtomicBool,
    seq: AtomicU64,
    valid: AtomicBool,
    left: AtomicI32,
    top: AtomicI32,
    right: AtomicI32,
    bottom: AtomicI32,
}

impl AtomicOptionalRectPx {
    const fn new() -> Self {
        Self {
            writer: AtomicBool::new(false),
            seq: AtomicU64::new(0),
            valid: AtomicBool::new(false),
            left: AtomicI32::new(0),
            top: AtomicI32::new(0),
            right: AtomicI32::new(0),
            bottom: AtomicI32::new(0),
        }
    }

    fn store(&self, rect: Option<RectPx>) {
        while self
            .writer
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            std::hint::spin_loop();
        }
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s.wrapping_add(1), Ordering::Release);
        match rect {
            Some(r) => {
                self.left.store(r.left, Ordering::Relaxed);
                self.top.store(r.top, Ordering::Relaxed);
                self.right.store(r.right, Ordering::Relaxed);
                self.bottom.store(r.bottom, Ordering::Relaxed);
                self.valid.store(true, Ordering::Release);
            }
            None => {
                self.valid.store(false, Ordering::Release);
            }
        }
        self.seq.store(s.wrapping_add(2), Ordering::Release);
        self.writer.store(false, Ordering::Release);
    }

    #[inline]
    fn load(&self) -> Option<RectPx> {
        for _ in 0..8 {
            let s1 = self.seq.load(Ordering::Acquire);
            if (s1 & 1) != 0 {
                std::hint::spin_loop();
                continue;
            }
            let rect = if self.valid.load(Ordering::Acquire) {
                Some(RectPx::new(
                    self.left.load(Ordering::Relaxed),
                    self.top.load(Ordering::Relaxed),
                    self.right.load(Ordering::Relaxed),
                    self.bottom.load(Ordering::Relaxed),
                ))
            } else {
                None
            };
            let s2 = self.seq.load(Ordering::Acquire);
            if s1 == s2 {
                return rect;
            }
        }
        if self.valid.load(Ordering::Acquire) {
            Some(RectPx::new(
                self.left.load(Ordering::Relaxed),
                self.top.load(Ordering::Relaxed),
                self.right.load(Ordering::Relaxed),
                self.bottom.load(Ordering::Relaxed),
            ))
        } else {
            None
        }
    }
}

fn decode_wm_dpichanged(wparam: WPARAM, lparam: LPARAM) -> PendingDpiReposition {
    let dpi_x = (wparam.0 & 0xFFFF) as u32;
    let dpi_y = ((wparam.0 >> 16) & 0xFFFF) as u32;
    let suggested_rect = if lparam.0 != 0 {
        // SAFETY: Win32 `WM_DPICHANGED` passes a valid `*const RECT` in `lParam` when non-null.
        let rc = unsafe { *(lparam.0 as *const RECT) };
        Some(RectPx::new(rc.left, rc.top, rc.right, rc.bottom))
    } else {
        None
    };
    PendingDpiReposition {
        dpi_x,
        dpi_y,
        suggested_rect,
    }
}

fn decode_wm_windowpos(lparam: LPARAM) -> PendingGeometryChange {
    if lparam.0 == 0 {
        return PendingGeometryChange::default();
    }
    // SAFETY: Win32 `WM_WINDOWPOSCHANGED` passes a valid `*const WINDOWPOS` in `lParam` when non-null.
    let wp = unsafe { *(lparam.0 as *const WINDOWPOS) };
    let pos_px = if (wp.flags & SWP_NOMOVE).0 == 0 {
        Some((wp.x, wp.y))
    } else {
        None
    };
    let size_px = if (wp.flags & SWP_NOSIZE).0 == 0 {
        Some((wp.cx, wp.cy))
    } else {
        None
    };
    PendingGeometryChange { pos_px, size_px }
}

/// Ensures `MenuSurfaceSubclass::set_interactive_client_rect` stores local client coordinates
/// `(0, 0, client_w, client_h)` rather than virtual-screen coordinates on negative-X / positive-Y
/// secondary monitors (e.g. `[-1920, 0, 0, 28]` or `[0, 1440, 1920, 1468]`).
fn normalize_client_rect_for_hwnd(hwnd: HWND, rect: RectPx) -> RectPx {
    if rect.is_empty() {
        return rect;
    }
    let mut origin = POINT { x: 0, y: 0 };
    let mut client_rc = RECT::default();
    let ok = unsafe {
        IsWindow(Some(hwnd)).as_bool()
            && ClientToScreen(hwnd, &mut origin).as_bool()
            && GetClientRect(hwnd, &mut client_rc).is_ok()
    };
    if !ok || (origin.x == 0 && origin.y == 0) {
        return rect;
    }
    let client_w = client_rc.right - client_rc.left;
    let client_h = client_rc.bottom - client_rc.top;
    if client_w <= 0 || client_h <= 0 {
        return rect;
    }
    let outside_client =
        rect.left < 0 || rect.top < 0 || rect.left >= client_w || rect.top >= client_h;
    if !outside_client {
        return rect;
    }
    let shifted = RectPx::new(
        rect.left - origin.x,
        rect.top - origin.y,
        rect.right - origin.x,
        rect.bottom - origin.y,
    );
    if shifted.left >= 0
        && shifted.top >= 0
        && shifted.right <= client_w
        && shifted.bottom <= client_h
        && !shifted.is_empty()
    {
        shifted
    } else {
        rect
    }
}

/// Axis-aligned client-space rectangle in physical pixels using Win32 half-open bounds
/// (`[left, right) x [top, bottom)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RectPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectPx {
    /// Constructs a `RectPx` from physical-pixel client bounds.
    #[inline]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Converts a DIP rectangle `(x, y, w, h)` to physical pixels using `dpi_scale`.
    ///
    /// Uses `floor()` for `left`/`top` and `ceil()` for `right`/`bottom` so fractional-DPI
    /// interactive edges are always covered without sub-pixel dead zones. Non-positive or
    /// non-finite `dpi_scale` falls back to `1.0`. Non-positive width/height produces an empty
    /// rectangle (`right == left` or `bottom == top`).
    #[inline]
    pub fn from_dip(x: f32, y: f32, w: f32, h: f32, dpi_scale: f32) -> Self {
        let scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
            dpi_scale
        } else {
            1.0
        };
        if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
            return Self::default();
        }
        let left = (x * scale).floor() as i32;
        let top = (y * scale).floor() as i32;
        let right = if w > 0.0 {
            ((x + w) * scale).ceil() as i32
        } else {
            left
        };
        let bottom = if h > 0.0 {
            ((y + h) * scale).ceil() as i32
        } else {
            top
        };
        Self {
            left,
            top,
            right: right.max(left),
            bottom: bottom.max(top),
        }
    }

    /// Returns `true` if the rectangle has zero or negative area.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    /// Width in physical pixels (clamped to `>= 0`).
    #[inline]
    pub const fn width(&self) -> i32 {
        if self.right > self.left {
            self.right - self.left
        } else {
            0
        }
    }

    /// Height in physical pixels (clamped to `>= 0`).
    #[inline]
    pub const fn height(&self) -> i32 {
        if self.bottom > self.top {
            self.bottom - self.top
        } else {
            0
        }
    }

    /// Returns `true` if physical client point `(x, y)` lies inside `[left, right) x [top, bottom)`.
    #[inline]
    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    /// Constructs a full-width bottom-edge wake strip in physical pixels for an auto-hidden Dock.
    ///
    /// Returns `[0, width_px) x [height_px - clamped_strip, height_px)`, or an empty rectangle if
    /// any dimension is non-positive.
    #[inline]
    pub const fn bottom_wake_strip(width_px: i32, height_px: i32, strip_px: i32) -> Self {
        if width_px <= 0 || height_px <= 0 || strip_px <= 0 {
            return Self::new(0, 0, 0, 0);
        }
        let clamped_strip = if strip_px > height_px {
            height_px
        } else {
            strip_px
        };
        Self::new(0, height_px - clamped_strip, width_px, height_px)
    }

    /// Constructs a horizontally centered bottom-edge wake strip in physical pixels.
    ///
    /// Useful when only a centered band along the bottom of an auto-hidden Dock window should
    /// wake the Dock while keeping far-left and far-right screen corners click-through.
    #[inline]
    pub const fn centered_bottom_wake_strip(
        window_width_px: i32,
        window_height_px: i32,
        strip_width_px: i32,
        strip_height_px: i32,
    ) -> Self {
        if window_width_px <= 0
            || window_height_px <= 0
            || strip_width_px <= 0
            || strip_height_px <= 0
        {
            return Self::new(0, 0, 0, 0);
        }
        let clamped_w = if strip_width_px > window_width_px {
            window_width_px
        } else {
            strip_width_px
        };
        let clamped_h = if strip_height_px > window_height_px {
            window_height_px
        } else {
            strip_height_px
        };
        let left = (window_width_px - clamped_w) / 2;
        Self::new(
            left,
            window_height_px - clamped_h,
            left + clamped_w,
            window_height_px,
        )
    }
}

#[derive(Debug, Default)]
struct AtomicHitCache {
    valid: AtomicBool,
    left: AtomicI32,
    top: AtomicI32,
    right: AtomicI32,
    bottom: AtomicI32,
}

impl AtomicHitCache {
    fn from_rects(rects: &[RectPx]) -> Self {
        let cache = Self::default();
        cache.update(rects);
        cache
    }

    fn update(&self, rects: &[RectPx]) {
        let mut union: Option<RectPx> = None;
        for &r in rects {
            if r.is_empty() {
                continue;
            }
            union = Some(match union {
                None => r,
                Some(acc) => RectPx {
                    left: acc.left.min(r.left),
                    top: acc.top.min(r.top),
                    right: acc.right.max(r.right),
                    bottom: acc.bottom.max(r.bottom),
                },
            });
        }
        if let Some(u) = union {
            self.left.store(u.left, Ordering::Relaxed);
            self.top.store(u.top, Ordering::Relaxed);
            self.right.store(u.right, Ordering::Relaxed);
            self.bottom.store(u.bottom, Ordering::Relaxed);
            self.valid.store(true, Ordering::Release);
        } else {
            self.valid.store(false, Ordering::Release);
        }
    }

    #[inline]
    fn contains(&self, x: i32, y: i32) -> bool {
        if !self.valid.load(Ordering::Acquire) {
            return false;
        }
        x >= self.left.load(Ordering::Relaxed)
            && x < self.right.load(Ordering::Relaxed)
            && y >= self.top.load(Ordering::Relaxed)
            && y < self.bottom.load(Ordering::Relaxed)
    }
}

/// Thread-safe set of interactive client-space pixel rectangles for `WM_NCHITTEST` hit-testing.
///
/// Cheap to clone (`Arc`-backed): pass one clone into [`ClickThroughSubclass::install`] and keep
/// another handle in the UI/app layer to update regions whenever the Dock resizes or animates.
#[derive(Debug, Clone, Default)]
pub struct InteractiveHitRegions {
    regions: Arc<RwLock<Vec<RectPx>>>,
    /// Lock-free atomic bounding-box fallback read by `WM_NCHITTEST` if `try_read()` sees contention.
    atomic_cache: Arc<AtomicHitCache>,
    /// When `true` (e.g. Dock is auto-hidden / slid out), `WM_NCHITTEST` unconditionally returns
    /// `HTTRANSPARENT` (`-1`) across the ENTIRE window without intercepting any strip or region.
    click_through_all: Arc<AtomicBool>,
}

impl InteractiveHitRegions {
    /// Creates an initially empty region set (entire window is click-through air until updated).
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a region set initialized with `rects`.
    pub fn with_regions(rects: &[RectPx]) -> Self {
        Self {
            regions: Arc::new(RwLock::new(rects.to_vec())),
            atomic_cache: Arc::new(AtomicHitCache::from_rects(rects)),
            click_through_all: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Enables or disables unconditional whole-window click-through (`WM_NCHITTEST -> HTTRANSPARENT`
    /// everywhere, including the bottom screen edge).
    #[inline]
    pub fn set_click_through_all(&self, click_through: bool) {
        self.click_through_all
            .store(click_through, Ordering::Release);
    }

    /// Returns `true` if whole-window click-through is currently active.
    #[inline]
    pub fn is_click_through_all(&self) -> bool {
        self.click_through_all.load(Ordering::Acquire)
    }

    /// Replaces the interactive hit-test rectangles atomically.
    pub fn set_regions(&self, rects: &[RectPx]) {
        self.atomic_cache.update(rects);
        let mut guard = self
            .regions
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.clear();
        guard.extend_from_slice(rects);
    }

    /// Convenience helper replacing the interactive region set with a single rectangle.
    pub fn set_single_region(&self, rect: RectPx) {
        self.set_regions(&[rect]);
    }

    /// Clears all interactive rectangles, making the entire window click-through air.
    pub fn clear(&self) {
        self.set_regions(&[]);
    }

    /// Returns a snapshot copy of the current interactive rectangles.
    pub fn regions(&self) -> Vec<RectPx> {
        self.regions
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Returns `true` if client-space physical pixel `(x, y)` hits any interactive rectangle.
    ///
    /// Never blocks: uses `try_read()` and falls back immediately to the lock-free atomic cached
    /// bounding box if a writer is currently updating the region list.
    #[inline]
    pub fn contains_point(&self, x: i32, y: i32) -> bool {
        if self.is_click_through_all() {
            return false;
        }
        match self.regions.try_read() {
            Ok(guard) => guard.iter().any(|r| r.contains(x, y)),
            Err(TryLockError::WouldBlock) => self.atomic_cache.contains(x, y),
            Err(TryLockError::Poisoned(poisoned)) => {
                poisoned.into_inner().iter().any(|r| r.contains(x, y))
            }
        }
    }
}

/// Snapshot of Win32 keyboard & mouse modifier keys during pointer or wheel events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PointerModifiers {
    pub alt: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub left_button: bool,
    pub right_button: bool,
}

#[inline]
fn is_vk_down_live(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: `GetKeyState` / `GetAsyncKeyState` high bit (`0x8000`) queries are read-only.
    unsafe {
        ((GetKeyState(i32::from(vk.0)) as u16) & 0x8000) != 0
            || ((GetAsyncKeyState(i32::from(vk.0)) as u16) & 0x8000) != 0
    }
}

/// Returns `true` if either Alt key (`VK_MENU`) is currently pressed.
#[inline]
pub fn is_alt_key_down() -> bool {
    is_vk_down_live(VK_MENU)
}

/// Returns `true` when the primary left or right mouse button is physically pressed
/// (`GetAsyncKeyState(VK_LBUTTON) < 0 || GetAsyncKeyState(VK_RBUTTON) < 0`).
#[inline]
pub fn is_any_mouse_button_down() -> bool {
    unsafe {
        GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0 || GetAsyncKeyState(i32::from(VK_RBUTTON.0)) < 0
    }
}

/// Samples current modifier & mouse-button state synchronously.
#[inline]
pub fn current_pointer_modifiers() -> PointerModifiers {
    PointerModifiers {
        alt: is_vk_down_live(VK_MENU),
        ctrl: is_vk_down_live(VK_CONTROL),
        shift: is_vk_down_live(VK_SHIFT),
        left_button: is_vk_down_live(VK_LBUTTON),
        right_button: is_vk_down_live(VK_RBUTTON),
    }
}

#[inline]
fn modifiers_from_mouse_wparam(wparam_low: usize) -> PointerModifiers {
    PointerModifiers {
        alt: is_alt_key_down(),
        ctrl: (wparam_low & MK_CONTROL_MASK) != 0 || is_vk_down_live(VK_CONTROL),
        shift: (wparam_low & MK_SHIFT_MASK) != 0 || is_vk_down_live(VK_SHIFT),
        left_button: (wparam_low & MK_LBUTTON_MASK) != 0 || is_vk_down_live(VK_LBUTTON),
        right_button: (wparam_low & MK_RBUTTON_MASK) != 0 || is_vk_down_live(VK_RBUTTON),
    }
}

#[inline]
fn client_to_screen_px(hwnd: HWND, cx: i32, cy: i32) -> (i32, i32) {
    let mut pt = POINT { x: cx, y: cy };
    // SAFETY: `hwnd` is the active window receiving the message.
    if unsafe { ClientToScreen(hwnd, &mut pt).as_bool() } {
        (pt.x, pt.y)
    } else {
        (cx, cy)
    }
}

#[inline]
fn screen_to_client_px(hwnd: HWND, sx: i32, sy: i32) -> (i32, i32) {
    let mut pt = POINT { x: sx, y: sy };
    // SAFETY: `hwnd` is the active window receiving the message.
    if unsafe { ScreenToClient(hwnd, &mut pt).as_bool() } {
        (pt.x, pt.y)
    } else {
        (sx, sy)
    }
}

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
struct DockPressState {
    down_client_px: (i32, i32),
    down_physical_cursor_px: Option<(i32, i32)>,
    down_at: Instant,
    modifiers: PointerModifiers,
    moved_beyond_threshold: bool,
    long_press_fired: bool,
}

/// Shared state passed via `dwRefData` to [`subclass_proc`].
struct SubclassState {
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

/// Validates `hwnd`'s update region (suppressing `WM_ERASEBKGND`) and pairs `BeginPaint`/`EndPaint`
/// to clear Windows' internal `QS_PAINT` flag so hidden or repositioning `WS_EX_NOREDIRECTIONBITMAP`
/// overlays never enter a 100% CPU `WM_PAINT` repost loop.
#[inline]
pub(crate) fn validate_and_complete_paint(hwnd: HWND) {
    // SAFETY: `hwnd` is the active window currently handling `WM_PAINT`.
    unsafe {
        let _ = ValidateRect(Some(hwnd), None);
        let mut ps = PAINTSTRUCT::default();
        let _ = BeginPaint(hwnd, &mut ps);
        let _ = EndPaint(hwnd, &ps);
    }
}

/// Decodes signed 16-bit `(x, y)` coordinates from a Win32 `LPARAM` (`WM_NCHITTEST`,
/// `WM_MOUSEMOVE`, `WM_LBUTTONDOWN`/`UP`, `WM_RBUTTONDOWN`/`UP`, `WM_MOUSEWHEEL`, `WM_MOVE`).
///
/// Multi-monitor layouts place left/top secondary monitors at negative virtual-screen coordinates
/// (e.g. `x = -1920..-1`), so signed `i16 -> i32` sign-extension is mandatory.
#[inline]
pub const fn decode_lparam_screen_xy(lparam: isize) -> (i32, i32) {
    let x = (lparam & 0xFFFF) as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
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

    /// Starts or stops the repeating `8ms` Dock animation frame timer (`DOCK_ANIM_TIMER_ID`).
    pub fn set_anim_timer_active(&self, active: bool) {
        if active {
            if self.state.detached.load(Ordering::Acquire)
                || unsafe { !IsWindow(Some(self.hwnd)).as_bool() }
            {
                self.state.anim_timer_active.store(false, Ordering::Release);
                return;
            }
            if !self.state.anim_timer_active.swap(true, Ordering::AcqRel) {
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
                }
            }
        } else if self.state.anim_timer_active.swap(false, Ordering::AcqRel)
            && unsafe { IsWindow(Some(self.hwnd)).as_bool() }
        {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), DOCK_ANIM_TIMER_ID);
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
fn decode_utf16_nul_truncated(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Decodes a bounded NUL-terminated UTF-16 string pointer into a `String`, returning `None` for
/// null pointers or empty strings.
///
/// # Safety
/// When `ptr` is non-null, it must point to a readable NUL-terminated UTF-16 string in the current
/// process address space (bounded by `max_chars` code units before NUL).
unsafe fn decode_utf16_ptr_bounded(ptr: *const u16, max_chars: usize) -> Option<String> {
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

fn decode_drop_files(hwnd: HWND, hdrop: HDROP) -> DockDropFilesEvent {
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
fn exceeds_drag_threshold(dx: i32, dy: i32, scale: f32) -> bool {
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
        WM_RBUTTONDOWN | WM_RBUTTONUP => {
            let mut sync_winit_pos = false;
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                sync_winit_pos = state.vsync_hover_sampling.load(Ordering::Acquire);
                if umsg == WM_RBUTTONDOWN {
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

/// Queries the current cursor position in physical screen pixels (`GetCursorPos`).
pub fn sync_cursor_screen_point() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

/// Samples the current OS cursor position (`GetCursorPos`) and maps it into `hwnd`'s client
/// physical pixel coordinates via `ScreenToClient`.
pub fn sample_cursor_client_px(hwnd: isize) -> Option<(i32, i32)> {
    if hwnd == 0 {
        return None;
    }
    let hwnd_win = HWND(hwnd as *mut _);
    let mut pt = POINT::default();
    // SAFETY: `GetCursorPos` writes into our stack `POINT`; `ScreenToClient` validates `hwnd_win`.
    if unsafe { GetCursorPos(&mut pt) }.is_err() {
        return None;
    }
    if unsafe { ScreenToClient(hwnd_win, &mut pt).as_bool() } {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

/// Samples the current OS cursor position (`GetCursorPos` + `ScreenToClient`) in floating-point
/// DIP coordinates relative to `hwnd`'s client origin with zero integer rounding.
#[inline]
pub fn sample_cursor_client_dip(hwnd: isize, dpi_scale: f32) -> Option<(f32, f32)> {
    let (cx, cy) = sample_cursor_client_px(hwnd)?;
    let scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    Some((cx as f32 / scale, cy as f32 / scale))
}

/// Display or DPI environment change observed by [`MenuSurfaceSubclass`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayChangeKind {
    DpiChanged,
    DisplayChange,
    SettingChangeWorkArea,
}

/// Classification of a `WM_SETTINGCHANGE` broadcast observed by [`MenuSurfaceSubclass`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingChangeKind {
    /// `SPI_SETCLIENTAREAANIMATION` (`0x1043`): Windows animation / Reduce Motion toggle.
    ClientAreaAnimation,
    /// `SPI_SETANIMATION` (`0x0049`): Windows window minimize/maximize animation
    /// (`ANIMATIONINFO.iMinAnimate`).
    WindowAnimation,
    /// `SPI_SETWORKAREA` (`0x002F`): monitor work-area change.
    WorkArea,
    /// Any other `SPI_*` action or `0` (string-keyed area broadcast).
    Other(u32),
}

/// System-wide setting change payload forwarded from `WM_SETTINGCHANGE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingChangeEvent {
    pub action: u32,
    pub area: Option<String>,
    pub kind: SettingChangeKind,
}

impl SettingChangeEvent {
    /// Classifies a raw `(wParam, area)` `WM_SETTINGCHANGE` broadcast into a [`SettingChangeEvent`].
    pub fn from_raw(action: u32, area: Option<String>) -> Self {
        let kind = if action == SPI_SETCLIENTAREAANIMATION.0 {
            SettingChangeKind::ClientAreaAnimation
        } else if action == SPI_SETANIMATION.0 {
            SettingChangeKind::WindowAnimation
        } else if action == SPI_SETWORKAREA.0 {
            SettingChangeKind::WorkArea
        } else {
            SettingChangeKind::Other(action)
        };
        Self { action, area, kind }
    }

    /// Returns `true` if this `WM_SETTINGCHANGE` may alter Windows window/client-area animation
    /// preferences (`SPI_SETCLIENTAREAANIMATION` `0x1043`, `SPI_SETANIMATION` `0x0049`,
    /// `SPI_SETUIEFFECTS` `0x103F`, `"WindowMetrics"`, `"VisualEffects"`, `"Accessibility"`,
    /// `"Policy"`, or a generic `wParam == 0` broadcast with null/empty `lParam` area).
    ///
    /// Upper layers use this predicate to refresh `are_window_animations_disabled()` strictly on
    /// `WM_SETTINGCHANGE` events with zero polling.
    pub fn affects_window_animations(&self) -> bool {
        if matches!(
            self.kind,
            SettingChangeKind::ClientAreaAnimation | SettingChangeKind::WindowAnimation
        ) || self.action == SPI_SETCLIENTAREAANIMATION.0
            || self.action == SPI_SETANIMATION.0
            || self.action == SPI_SETUIEFFECTS.0
        {
            return true;
        }
        // Generic `WM_SETTINGCHANGE(wParam = 0, lParam = NULL / "")` broadcast signals a broad
        // system-settings refresh where callers should re-query animation parameters.
        if self.action == 0 && self.area.as_deref().is_none_or(str::is_empty) {
            return true;
        }
        matches!(
            self.area.as_deref().map(str::to_ascii_lowercase).as_deref(),
            Some("windowmetrics" | "visualeffects" | "accessibility" | "policy")
        )
    }

    /// Returns `true` if this `WM_SETTINGCHANGE` may alter Windows animation / Reduce Motion state.
    ///
    /// Backward-compatible predicate delegating to [`Self::affects_window_animations`], so
    /// existing listeners also receive `SPI_SETANIMATION` (`0x0049`), `"WindowMetrics"`, and
    /// generic `wParam == 0` broadcasts without polling.
    pub fn affects_reduce_motion(&self) -> bool {
        self.affects_window_animations()
    }

    /// Returns `true` if this `WM_SETTINGCHANGE` may alter Windows Transparency Effects or High
    /// Contrast (`Reduce Transparency`).
    pub fn affects_reduce_transparency(&self) -> bool {
        // `SPI_SETHIGHCONTRAST` (`0x0043`).
        if self.action == 0x0043 {
            return true;
        }
        matches!(
            self.area.as_deref().map(str::to_ascii_lowercase).as_deref(),
            Some(
                "immersivecolorset"
                    | "visualeffects"
                    | "accessibility"
                    | "policy"
                    | "personalize"
            )
        )
    }
}

/// Queries Windows `SPI_GETCLIENTAREAANIMATION` (`true` = animations enabled, `false` = Reduce Motion).
pub fn is_client_area_animation_enabled() -> bool {
    let mut enabled: i32 = 1;
    // SAFETY: `SystemParametersInfoW` writes a `BOOL` (`i32`) into `enabled`.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() { enabled != 0 } else { true }
}

/// Pointer, mouse-wheel, drag-capture, live `VK_MENU` (`Alt`), and `WM_SETTINGCHANGE` events
/// emitted by [`MenuSurfaceSubclass`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuSurfaceEvent {
    MouseDown {
        msg: u32,
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
        modifiers: PointerModifiers,
    },
    MouseMove {
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
        modifiers: PointerModifiers,
        left_button_down: bool,
    },
    MouseUp {
        msg: u32,
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
        modifiers: PointerModifiers,
    },
    MouseLeave,
    CaptureChanged,
    MouseWheel {
        delta: i16,
        client_x: i32,
        client_y: i32,
        screen_x: i32,
        screen_y: i32,
        modifiers: PointerModifiers,
    },
    AltKeyChanged {
        alt_down: bool,
    },
    SettingChange(SettingChangeEvent),
    StateUpdated,
}

/// Callback invoked for [`MenuSurfaceEvent`]s on `MenuBar` / `PopoverWindow` / `SpotlightWindow`.
pub type MenuSurfaceEventHook = Arc<dyn Fn(MenuSurfaceEvent) + Send + Sync>;

type MouseDownHook = Arc<dyn Fn(u32, i32, i32) + Send + Sync>;

/// Callback invoked for `WM_DISPLAYCHANGE` / `WM_DPICHANGED` notifications on [`ClickThroughSubclass`]
/// and [`MenuSurfaceSubclass`].
pub type DisplayChangeHook = Arc<dyn Fn(DisplayChangeKind) + Send + Sync>;

struct MenuSurfaceState {
    allow_activate: bool,
    on_mouse_down: RwLock<Option<MouseDownHook>>,
    on_display_change: RwLock<Option<DisplayChangeHook>>,
    on_event: RwLock<Option<MenuSurfaceEventHook>>,
    capture_on_left_down: AtomicBool,
    capture_regions: RwLock<Option<InteractiveHitRegions>>,
    interactive_client_rect: AtomicOptionalRectPx,
    menubar_full_client_hit_test: AtomicBool,
    drag_capturing: AtomicBool,
    last_alt_down: AtomicBool,
    tracking_mouse_leave: AtomicBool,
    state_update_pending: AtomicBool,
    is_repositioning_hwnd: Arc<AtomicBool>,
    paint_suppressed: AtomicBool,
    pending_dpi: Arc<PendingDpiSlot>,
    raw_mouse_dy_px: Arc<AtomicI32>,
    raw_mouse_is_absolute: Arc<AtomicBool>,
    raw_input_registered: AtomicBool,
    detached: AtomicBool,
}

impl MenuSurfaceState {
    fn emit(&self, event: MenuSurfaceEvent) {
        let cb = self
            .on_event
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb(event);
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

    fn has_event_hook(&self) -> bool {
        self.on_event
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
    }

    fn clear_hooks(&self) {
        *self
            .on_event
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .on_display_change
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .on_mouse_down
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }
}

/// Non-activating interactive surface subclass (`MenuBar`, `PopoverWindow`, `SpotlightWindow`)
/// guaranteeing `WM_NCHITTEST -> HTCLIENT`, `WM_MOUSEACTIVATE -> MA_NOACTIVATE` (unless
/// `allow_activate` is true), pointer/wheel/capture hooks, live `VK_MENU` (`Alt`) tracking,
/// `WM_DPICHANGED`/`WM_DISPLAYCHANGE`, and `WM_SETTINGCHANGE` (`SPI_SETCLIENTAREAANIMATION`)
/// forwarding (without triggering WorkArea layout loops).
pub struct MenuSurfaceSubclass {
    hwnd: HWND,
    subclass_id: usize,
    state: Arc<MenuSurfaceState>,
    raw_ref_ptr: *const MenuSurfaceState,
}

unsafe impl Send for MenuSurfaceSubclass {}

impl MenuSurfaceSubclass {
    /// Installs [`MenuSurfaceSubclass`] on `hwnd`.
    pub fn install(
        hwnd: isize,
        allow_activate: bool,
        on_mouse_down: Option<MouseDownHook>,
        on_display_change: Option<DisplayChangeHook>,
    ) -> Result<Self> {
        Self::install_with_events(hwnd, allow_activate, on_mouse_down, on_display_change, None)
    }

    /// Installs [`MenuSurfaceSubclass`] on `hwnd` with an optional [`MenuSurfaceEventHook`] for
    /// `WM_MOUSEWHEEL`, pointer modifiers, press-drag-release capture, live `VK_MENU` tracking, and
    /// `WM_SETTINGCHANGE`.
    pub fn install_with_events(
        hwnd: isize,
        allow_activate: bool,
        on_mouse_down: Option<MouseDownHook>,
        on_display_change: Option<DisplayChangeHook>,
        on_event: Option<MenuSurfaceEventHook>,
    ) -> Result<Self> {
        if hwnd == 0 {
            return Err(CompositorError::InvalidHwnd(hwnd));
        }
        let hwnd_win = HWND(hwnd as *mut _);
        if unsafe { !IsWindow(Some(hwnd_win)).as_bool() } {
            return Err(CompositorError::InvalidHwnd(hwnd));
        }

        // Ensure the window class carries CS_DBLCLKS so native double-click messages
        // (`WM_LBUTTONDBLCLK`) are always dispatched on MenuBar / tray icons.
        unsafe {
            let cur_style = GetClassLongPtrW(hwnd_win, GCL_STYLE);
            let desired = cur_style | (CS_DBLCLKS.0 as usize);
            if desired != cur_style {
                let _ = SetClassLongPtrW(hwnd_win, GCL_STYLE, desired as isize);
            }
        }

        let subclass_id = NEXT_SUBCLASS_ID.fetch_add(1, Ordering::Relaxed);
        let state = Arc::new(MenuSurfaceState {
            allow_activate,
            on_mouse_down: RwLock::new(on_mouse_down),
            on_display_change: RwLock::new(on_display_change),
            on_event: RwLock::new(on_event),
            capture_on_left_down: AtomicBool::new(false),
            capture_regions: RwLock::new(None),
            interactive_client_rect: AtomicOptionalRectPx::new(),
            menubar_full_client_hit_test: AtomicBool::new(false),
            drag_capturing: AtomicBool::new(false),
            last_alt_down: AtomicBool::new(is_alt_key_down()),
            tracking_mouse_leave: AtomicBool::new(false),
            state_update_pending: AtomicBool::new(false),
            is_repositioning_hwnd: Arc::new(AtomicBool::new(false)),
            paint_suppressed: AtomicBool::new(false),
            pending_dpi: Arc::new(PendingDpiSlot::new()),
            raw_mouse_dy_px: Arc::new(AtomicI32::new(0)),
            raw_mouse_is_absolute: Arc::new(AtomicBool::new(false)),
            raw_input_registered: AtomicBool::new(false),
            detached: AtomicBool::new(false),
        });
        let raw_ref_ptr = Arc::into_raw(Arc::clone(&state));

        let installed = unsafe {
            SetWindowSubclass(
                hwnd_win,
                Some(menu_surface_subclass_proc),
                subclass_id,
                raw_ref_ptr as usize,
            )
            .as_bool()
        };
        if !installed {
            unsafe {
                drop(Arc::from_raw(raw_ref_ptr));
            }
            return Err(CompositorError::win32(
                "SetWindowSubclass(MenuSurfaceSubclass)",
                format!("failed to install menu surface subclass on HWND 0x{hwnd:x}"),
            ));
        }

        Ok(Self {
            hwnd: hwnd_win,
            subclass_id,
            state,
            raw_ref_ptr,
        })
    }

    /// Replaces or clears the [`MenuSurfaceEventHook`] callback.
    pub fn set_event_hook(&self, on_event: Option<MenuSurfaceEventHook>) {
        let mut guard = self
            .state
            .on_event
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = on_event;
    }

    /// Enables or disables automatic `SetCapture` on `WM_LBUTTONDOWN` for press-drag-release menu
    /// tracking across separate `MenuBar` and `PopoverWindow` HWNDs.
    pub fn set_capture_on_left_down(&self, enabled: bool) {
        self.state
            .capture_on_left_down
            .store(enabled, Ordering::Release);
    }

    /// Optionally restricts automatic `WM_LBUTTONDOWN` `SetCapture` to clicks inside `regions`.
    /// When `None`, any `WM_LBUTTONDOWN` captures when [`Self::set_capture_on_left_down`] is true.
    pub fn set_capture_hit_regions(&self, regions: Option<InteractiveHitRegions>) {
        let mut guard = self
            .state
            .capture_regions
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = regions;
    }

    /// Restricts `WM_NCHITTEST` `HTCLIENT` hit-testing to `rect` in **local client physical
    /// pixels** `(0, 0, client_w, client_h)` (returning `HTTRANSPARENT` outside `rect`), or
    /// restores whole-window `HTCLIENT` when `None`.
    ///
    /// Defensively normalizes virtual-screen rectangles accidentally passed for secondary monitors
    /// (e.g. `[-1920, 0, 0, 28]` or `[0, 1440, 1920, 1468]`) back into local client coordinates so
    /// secondary MenuBars never click-through. Stored lock-free for wait-free `WM_NCHITTEST`.
    pub fn set_interactive_client_rect(&self, rect: Option<RectPx>) {
        let normalized = rect.map(|r| normalize_client_rect_for_hwnd(self.hwnd, r));
        self.state.interactive_client_rect.store(normalized);
    }

    /// Convenience helper setting the interactive `WM_NCHITTEST` hit-rect to local client bounds
    /// `(0, 0, width_px.max(0), height_px.max(0))` (strictly local coordinates, never screen
    /// coordinates).
    pub fn set_interactive_client_size(&self, width_px: i32, height_px: i32) {
        self.state
            .interactive_client_rect
            .store(Some(RectPx::new(0, 0, width_px.max(0), height_px.max(0))));
    }

    /// Returns the currently installed local client interactive hit-rect, if any.
    #[inline]
    pub fn interactive_client_rect(&self) -> Option<RectPx> {
        self.state.interactive_client_rect.load()
    }

    /// Locks `WM_NCHITTEST` to full live client bounds `(0 <= cx < client_w && 0 <= cy < client_h)`
    /// via `GetClientRect` whenever `!paint_suppressed`, guaranteeing visible primary/secondary
    /// `MenuBar` surfaces unconditionally return `HTCLIENT` (zero click-through even if
    /// `interactive_client_rect` was not yet synced after a DPI or monitor change).
    #[inline]
    pub fn set_menubar_full_client_hit_test(&self, enabled: bool) {
        self.state
            .menubar_full_client_hit_test
            .store(enabled, Ordering::Release);
    }

    /// Returns `true` when full-client `MenuBar` `WM_NCHITTEST` mode is enabled.
    #[inline]
    pub fn is_menubar_full_client_hit_test(&self) -> bool {
        self.state
            .menubar_full_client_hit_test
            .load(Ordering::Acquire)
    }

    /// Marks whether this surface HWND is actively executing a cross-monitor `SetWindowPos`.
    #[inline]
    pub fn set_repositioning_hwnd(&self, repositioning: bool) {
        self.state
            .is_repositioning_hwnd
            .store(repositioning, Ordering::Release);
    }

    /// Returns `true` if either [`RepositionGuard`] or [`Self::set_repositioning_hwnd`] is active
    /// for this surface HWND.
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

    /// Suppresses `WM_PAINT` forwarding while hidden (`opacity == 0`), calling
    /// `ValidateRect(Some(hwnd), None)` before returning `LRESULT(0)` to prevent 100% CPU loops.
    #[inline]
    pub fn set_paint_suppressed(&self, suppressed: bool) {
        self.state
            .paint_suppressed
            .store(suppressed, Ordering::Release);
    }

    /// Returns `true` when `WM_PAINT` is suppressed (auto-validated) for this surface HWND.
    #[inline]
    pub fn is_paint_suppressed(&self) -> bool {
        self.state.paint_suppressed.load(Ordering::Acquire)
    }

    /// Returns a cloneable lock-free handle to the deferred DPI/geometry dirty slot.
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

    /// Coalesces and posts [`WM_APP_STATE_UPDATED`] to this window's message loop.
    pub fn post_state_updated(&self) -> bool {
        post_wm_app_state_updated(self.hwnd.0 as isize, &self.state.state_update_pending)
    }

    /// Registers lightweight `WM_INPUT` (`RIDEV_INPUTSINK`) relative mouse motion tracking on
    /// this HWND so the background Dock migration controller can observe downward push effort at
    /// exposed bottom monitor edges. Safe no-op if OS registration declines.
    pub fn enable_raw_mouse_input(&self) -> bool {
        if self.state.raw_input_registered.load(Ordering::Acquire) {
            return true;
        }
        if unsafe { !IsWindow(Some(self.hwnd)).as_bool() } {
            return false;
        }
        let dev = RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x02,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: self.hwnd,
        };
        let ok = unsafe {
            RegisterRawInputDevices(&[dev], size_of::<RAWINPUTDEVICE>() as u32).is_ok()
        };
        if ok {
            self.state
                .raw_input_registered
                .store(true, Ordering::Release);
        }
        ok
    }

    /// Returns a lock-free atomic handle accumulating positive downward relative mouse deltas
    /// (`lLastY > 0`) for cross-monitor Dock push acceleration.
    pub fn raw_mouse_dy_handle(&self) -> Arc<AtomicI32> {
        Arc::clone(&self.state.raw_mouse_dy_px)
    }

    /// Returns a lock-free atomic handle tracking whether the latest `WM_INPUT` pointer packet
    /// carried `MOUSE_MOVE_ABSOLUTE` (e.g. RDP, tablet, or touchscreen absolute pointing).
    pub fn raw_mouse_is_absolute_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.state.raw_mouse_is_absolute)
    }

    /// Explicitly acquires Win32 mouse capture (`SetCapture`) for the bound HWND during an active
    /// press-drag-release gesture.
    pub fn begin_drag_capture(&self) -> Result<()> {
        if unsafe { !IsWindow(Some(self.hwnd)).as_bool() } {
            return Err(CompositorError::InvalidHwnd(self.hwnd.0 as isize));
        }
        unsafe {
            let _ = SetCapture(self.hwnd);
        }
        self.state.drag_capturing.store(true, Ordering::Release);
        Ok(())
    }

    /// Releases Win32 mouse capture (`ReleaseCapture`) if currently held by this subclass.
    pub fn end_drag_capture(&self) {
        if self.state.drag_capturing.swap(false, Ordering::AcqRel) {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }

    /// Returns `true` while press-drag-release mouse capture is active.
    pub fn is_drag_capturing(&self) -> bool {
        self.state.drag_capturing.load(Ordering::Acquire)
    }

    /// Returns `true` if this surface permits Win32 click activation (`Spotlight` / `AppsLauncher`),
    /// or `false` when `WM_MOUSEACTIVATE` unconditionally returns `MA_NOACTIVATE` (`MenuBar` /
    /// `PopoverWindow`).
    #[inline]
    pub fn allows_activate(&self) -> bool {
        self.state.allow_activate
    }

    /// Returns the raw `HWND` value as `isize`.
    pub fn hwnd(&self) -> isize {
        self.hwnd.0 as isize
    }
}

impl Drop for MenuSurfaceSubclass {
    fn drop(&mut self) {
        self.state.clear_hooks();
        if self.state.detached.load(Ordering::Acquire) {
            return;
        }
        if self.state.drag_capturing.swap(false, Ordering::AcqRel) {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        let removed = unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                RemoveWindowSubclass(
                    self.hwnd,
                    Some(menu_surface_subclass_proc),
                    self.subclass_id,
                )
                .as_bool()
            } else {
                true
            }
        };
        if removed && !self.state.detached.swap(true, Ordering::AcqRel) {
            unsafe {
                drop(Arc::from_raw(self.raw_ref_ptr));
            }
        }
    }
}

fn decode_setting_change_area(lparam: LPARAM) -> Option<String> {
    if lparam.0 == 0 {
        return None;
    }
    const MAX_AREA_CHARS: usize = 256;
    // SAFETY: Win32 `WM_SETTINGCHANGE` `lParam`, when non-null, points to a NUL-terminated
    // UTF-16 string in the current process address space.
    unsafe { decode_utf16_ptr_bounded(lparam.0 as *const u16, MAX_AREA_CHARS) }
}

unsafe extern "system" fn menu_surface_subclass_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    match umsg {
        WM_MOUSEACTIVATE => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if !state.allow_activate {
                    return LRESULT(MA_NOACTIVATE as isize);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_NCHITTEST => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if state.paint_suppressed.load(Ordering::Acquire) {
                    return LRESULT(HTTRANSPARENT as isize);
                }
                let (sx, sy) = decode_lparam_screen_xy(lparam.0);
                let mut pt = POINT { x: sx, y: sy };
                let mapped = unsafe { ScreenToClient(hwnd, &mut pt).as_bool() };
                let mut client_rc = RECT::default();
                let (client_w, client_h) = if unsafe { GetClientRect(hwnd, &mut client_rc).is_ok() }
                {
                    (
                        (client_rc.right - client_rc.left).max(0),
                        (client_rc.bottom - client_rc.top).max(0),
                    )
                } else {
                    (0, 0)
                };

                if state.menubar_full_client_hit_test.load(Ordering::Acquire) {
                    if mapped
                        && client_w > 0
                        && client_h > 0
                        && pt.x >= 0
                        && pt.x < client_w
                        && pt.y >= 0
                        && pt.y < client_h
                    {
                        return LRESULT(HTCLIENT as isize);
                    }
                    return LRESULT(HTTRANSPARENT as isize);
                }

                if let Some(rect) = state.interactive_client_rect.load() {
                    if !mapped {
                        return LRESULT(HTTRANSPARENT as isize);
                    }
                    // Origin-anchored MenuBar bar rects (`left == 0 && top == 0`, unlike inset
                    // shadow-margin Popover/Spotlight cards where `left > 0 || top > 0`) union
                    // with live `GetClientRect` so a temporarily stale or un-synced width/height
                    // never causes click-through inside `(0 <= cx < client_w && 0 <= cy < client_h)`.
                    let effective = if rect.left == 0 && rect.top == 0 && client_w > 0 && client_h > 0
                    {
                        RectPx::new(0, 0, rect.right.max(client_w), rect.bottom.max(client_h))
                    } else {
                        rect
                    };
                    if effective.contains(pt.x, pt.y) {
                        return LRESULT(HTCLIENT as isize);
                    }
                    return LRESULT(HTTRANSPARENT as isize);
                }
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_MOUSEMOVE => {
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
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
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
                if state.has_event_hook() {
                    let (cx, cy) = decode_lparam_screen_xy(latest_lparam.0);
                    let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
                    let modifiers = modifiers_from_mouse_wparam(latest_wparam.0);
                    let left_button_down = (latest_wparam.0 & MK_LBUTTON_MASK) != 0;
                    if !left_button_down && state.drag_capturing.swap(false, Ordering::AcqRel) {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    }
                    state.emit(MenuSurfaceEvent::MouseMove {
                        client_x: cx,
                        client_y: cy,
                        screen_x: sx,
                        screen_y: sy,
                        modifiers,
                        left_button_down,
                    });
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, latest_wparam, latest_lparam) }
        }
        WM_MOUSELEAVE_MSG => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                state.tracking_mouse_leave.store(false, Ordering::Release);
                state.emit(MenuSurfaceEvent::MouseLeave);
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_APP_STATE_UPDATED => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                state.state_update_pending.store(false, Ordering::Release);
                state.emit(MenuSurfaceEvent::StateUpdated);
            }
            LRESULT(0)
        }
        WM_INPUT_MSG => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if state.raw_input_registered.load(Ordering::Acquire) {
                    let mut raw = RAWINPUT::default();
                    let mut size = size_of::<RAWINPUT>() as u32;
                    let header_size = size_of::<RAWINPUTHEADER>() as u32;
                    let bytes = unsafe {
                        GetRawInputData(
                            HRAWINPUT(lparam.0 as *mut _),
                            RID_INPUT,
                            Some((&mut raw as *mut RAWINPUT).cast()),
                            &mut size,
                            header_size,
                        )
                    };
                    if bytes != u32::MAX && raw.header.dwType == RIM_TYPEMOUSE.0 {
                        // SAFETY: `header.dwType == RIM_TYPEMOUSE` guarantees the `mouse` union field is active.
                        let mouse = unsafe { raw.data.mouse };
                        let is_abs = (mouse.usFlags.0 & RAW_MOUSE_MOVE_ABSOLUTE_FLAG) != 0;
                        state
                            .raw_mouse_is_absolute
                            .store(is_abs, Ordering::Release);
                        if !is_abs && mouse.lLastY > 0 {
                            state
                                .raw_mouse_dy_px
                                .fetch_add(mouse.lLastY, Ordering::Relaxed);
                        }
                    }
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                let (cx, cy) = decode_lparam_screen_xy(lparam.0);
                let mouse_cb = state
                    .on_mouse_down
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                if let Some(cb) = mouse_cb {
                    cb(umsg, cx, cy);
                }
                if (umsg == WM_LBUTTONDOWN || umsg == WM_LBUTTONDBLCLK)
                    && state.capture_on_left_down.load(Ordering::Acquire)
                {
                    let should_capture = {
                        let guard = state
                            .capture_regions
                            .read()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        match guard.as_ref() {
                            Some(regions) => regions.contains_point(cx, cy),
                            None => true,
                        }
                    };
                    if should_capture {
                        unsafe {
                            let _ = SetCapture(hwnd);
                        }
                        state.drag_capturing.store(true, Ordering::Release);
                    }
                }
                if state.has_event_hook() {
                    let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
                    let modifiers = modifiers_from_mouse_wparam(wparam.0);
                    state.emit(MenuSurfaceEvent::MouseDown {
                        msg: umsg,
                        client_x: cx,
                        client_y: cy,
                        screen_x: sx,
                        screen_y: sy,
                        modifiers,
                    });
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if umsg == WM_LBUTTONUP && state.drag_capturing.swap(false, Ordering::AcqRel) {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                if state.has_event_hook() {
                    let (cx, cy) = decode_lparam_screen_xy(lparam.0);
                    let (sx, sy) = client_to_screen_px(hwnd, cx, cy);
                    let modifiers = modifiers_from_mouse_wparam(wparam.0);
                    state.emit(MenuSurfaceEvent::MouseUp {
                        msg: umsg,
                        client_x: cx,
                        client_y: cy,
                        screen_x: sx,
                        screen_y: sy,
                        modifiers,
                    });
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            if umsg == WM_CAPTURECHANGED && lparam.0 == hwnd.0 as isize {
                return unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
            }
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if state.drag_capturing.swap(false, Ordering::AcqRel) {
                    state.emit(MenuSurfaceEvent::CaptureChanged);
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_MOUSEWHEEL => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if state.has_event_hook() {
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
                    let (sx, sy) = decode_lparam_screen_xy(lparam.0);
                    let (cx, cy) = screen_to_client_px(hwnd, sx, sy);
                    let modifiers = modifiers_from_mouse_wparam(wparam.0 & 0xFFFF);
                    state.emit(MenuSurfaceEvent::MouseWheel {
                        delta,
                        client_x: cx,
                        client_y: cy,
                        screen_x: sx,
                        screen_y: sy,
                        modifiers,
                    });
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_SYSKEYDOWN | WM_SYSKEYUP | WM_KEYDOWN | WM_KEYUP => {
            if dw_ref_data != 0 {
                let vk = wparam.0 as u16;
                if vk == VK_MENU.0 || vk == VK_LMENU.0 || vk == VK_RMENU.0 {
                    let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                    let alt_down = if umsg == WM_KEYDOWN || umsg == WM_SYSKEYDOWN {
                        true
                    } else if vk == VK_LMENU.0 {
                        is_vk_down_live(VK_RMENU)
                    } else if vk == VK_RMENU.0 {
                        is_vk_down_live(VK_LMENU)
                    } else {
                        false
                    };
                    let prev = state.last_alt_down.swap(alt_down, Ordering::AcqRel);
                    if prev != alt_down {
                        state.emit(MenuSurfaceEvent::AltKeyChanged { alt_down });
                    }
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        WM_SETTINGCHANGE => {
            let r = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                if state.has_event_hook() {
                    let action = wparam.0 as u32;
                    let area = decode_setting_change_area(lparam);
                    state.emit(MenuSurfaceEvent::SettingChange(
                        SettingChangeEvent::from_raw(action, area),
                    ));
                }
            }
            r
        }
        WM_PAINT => {
            if dw_ref_data != 0 {
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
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
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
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
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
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
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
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
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                let pending = decode_wm_dpichanged(wparam, lparam);
                let repositioning = is_repositioning_hwnd(hwnd.0 as isize)
                    || state.is_repositioning_hwnd.load(Ordering::Acquire);
                if repositioning {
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
                let state = unsafe { &*(dw_ref_data as *const MenuSurfaceState) };
                state.try_emit_display_change(DisplayChangeKind::DisplayChange);
            }
            r
        }
        WM_NCDESTROY => {
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(menu_surface_subclass_proc), uid_subclass);
            }
            if dw_ref_data != 0 {
                let state_ptr = dw_ref_data as *const MenuSurfaceState;
                unsafe {
                    (*state_ptr).clear_hooks();
                }
                let already_detached = unsafe { (*state_ptr).detached.swap(true, Ordering::AcqRel) };
                if !already_detached {
                    unsafe {
                        drop(Arc::from_raw(state_ptr));
                    }
                }
            }
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        _ => unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_px_from_dip_scales_exact_and_fractional() {
        let r = RectPx::from_dip(100.0, 20.0, 480.0, 64.0, 1.5);
        assert_eq!(r, RectPx::new(150, 30, 870, 126));
        assert_eq!(r.width(), 720);
        assert_eq!(r.height(), 96);
        assert!(!r.is_empty());

        // Fractional boundaries expand conservatively (floor left/top, ceil right/bottom).
        let frac = RectPx::from_dip(10.2, 5.8, 20.3, 10.1, 1.0);
        assert_eq!(frac, RectPx::new(10, 5, 31, 16));

        // Zero/negative size yields empty rect.
        assert!(RectPx::from_dip(10.0, 10.0, 0.0, 50.0, 2.0).is_empty());
        assert!(RectPx::from_dip(10.0, 10.0, 50.0, -4.0, 2.0).is_empty());

        // Invalid DPI scale falls back to 1.0 instead of panicking or producing NaN.
        assert_eq!(
            RectPx::from_dip(12.0, 24.0, 100.0, 40.0, 0.0),
            RectPx::new(12, 24, 112, 64)
        );
        assert_eq!(
            RectPx::from_dip(12.0, 24.0, 100.0, 40.0, f32::NAN),
            RectPx::new(12, 24, 112, 64)
        );
    }

    #[test]
    fn rect_px_half_open_boundary_semantics() {
        let r = RectPx::new(100, 50, 300, 120);
        // Inclusive left/top edges.
        assert!(r.contains(100, 50));
        assert!(r.contains(299, 119));
        assert!(r.contains(200, 80));

        // Exclusive right/bottom edges and outside pixels.
        assert!(!r.contains(99, 50));
        assert!(!r.contains(100, 49));
        assert!(!r.contains(300, 50));
        assert!(!r.contains(100, 120));
        assert!(!r.contains(300, 120));
    }

    #[test]
    fn interactive_hit_regions_air_click_through_and_updates() {
        let regions = InteractiveHitRegions::new();
        // Empty region set -> every point is transparent air.
        assert!(!regions.contains_point(0, 0));
        assert!(!regions.contains_point(500, 80));

        // Dock pill + hover tooltip pill regions.
        let dock_pill = RectPx::from_dip(300.0, 62.0, 400.0, 60.0, 2.0);
        let tooltip = RectPx::from_dip(460.0, 18.0, 80.0, 26.0, 2.0);
        regions.set_regions(&[dock_pill, tooltip]);

        // Inside Dock pill -> interactive.
        assert!(regions.contains_point(600, 124));
        assert!(regions.contains_point(1000, 200));
        assert!(regions.contains_point(1399, 243));

        // Air directly left/right/above/below Dock pill -> click-through!
        assert!(!regions.contains_point(599, 200));
        assert!(!regions.contains_point(1400, 200));
        assert!(!regions.contains_point(700, 123));
        assert!(!regions.contains_point(1000, 244));

        // Inside hover tooltip -> interactive.
        assert!(regions.contains_point(950, 50));
        // Gap between tooltip bottom (88) and Dock pill top (124) -> click-through air.
        assert!(!regions.contains_point(950, 100));

        // Clearing returns to 100% air.
        regions.clear();
        assert!(!regions.contains_point(1000, 200));
    }

    #[test]
    fn bottom_wake_strip_and_auto_hide_hit_region_switching() {
        let strip = RectPx::bottom_wake_strip(1920, 128, 4);
        assert_eq!(strip, RectPx::new(0, 124, 1920, 128));
        assert!(strip.contains(0, 124));
        assert!(strip.contains(960, 127));
        assert!(!strip.contains(960, 123));

        // Oversized strip clamps to window height; non-positive inputs return empty.
        assert_eq!(RectPx::bottom_wake_strip(1920, 128, 300), RectPx::new(0, 0, 1920, 128));
        assert!(RectPx::bottom_wake_strip(1920, 128, 0).is_empty());
        assert!(RectPx::bottom_wake_strip(0, 128, 4).is_empty());

        let centered = RectPx::centered_bottom_wake_strip(1920, 128, 600, 4);
        assert_eq!(centered, RectPx::new(660, 124, 1260, 128));
        assert!(centered.contains(960, 126));
        assert!(!centered.contains(100, 126));

        // Switch InteractiveHitRegions between Dock pill and bottom 4px wake strip.
        let regions = InteractiveHitRegions::new();
        let dock_pill = RectPx::new(660, 56, 1260, 120);
        regions.set_single_region(dock_pill);
        assert!(regions.contains_point(960, 90));
        assert!(!regions.contains_point(100, 126));

        regions.set_single_region(strip);
        assert!(!regions.contains_point(960, 90));
        assert!(regions.contains_point(100, 126));
        assert!(regions.contains_point(960, 127));
    }

    #[test]
    fn decode_lparam_handles_negative_multimonitor_coords() {
        // (-120, -45) encoded as signed 16-bit pairs in LPARAM.
        let x: i16 = -120;
        let y: i16 = -45;
        let packed = ((y as u16 as usize) << 16) | (x as u16 as usize);
        assert_eq!(decode_lparam_screen_xy(packed as isize), (-120, -45));

        let pos_packed = ((1080u16 as usize) << 16) | (1920u16 as usize);
        assert_eq!(decode_lparam_screen_xy(pos_packed as isize), (1920, 1080));
    }

    #[test]
    fn live_hwnd_click_through_subclass_and_ncdestroy_cleanup() {
        use windows::Win32::Graphics::Gdi::ClientToScreen;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HTCLIENT, SendMessageW, WINDOW_STYLE, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows_core::w;

        // `SS_NOTIFY` (0x0100) makes the built-in STATIC class return `HTCLIENT` instead of
        // `HTTRANSPARENT` when `DefSubclassProc` delegates interactive pixels.
        const SS_NOTIFY: u32 = 0x0100;
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-hittest"),
                WINDOW_STYLE(WS_POPUP.0 | SS_NOTIFY),
                100,
                100,
                600,
                128,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let regions = InteractiveHitRegions::with_regions(&[RectPx::new(150, 40, 450, 120)]);
        let subclass =
            ClickThroughSubclass::install(hwnd.0 as isize, regions.clone()).expect("install");

        let pack_client = |cx: i32, cy: i32| -> LPARAM {
            let mut pt = POINT { x: cx, y: cy };
            unsafe {
                assert!(ClientToScreen(hwnd, &mut pt).as_bool());
            }
            let packed = ((pt.y as i16 as u16 as usize) << 16) | (pt.x as i16 as u16 as usize);
            LPARAM(packed as isize)
        };

        // Left air, upper air, right air -> HTTRANSPARENT (-1).
        for (cx, cy) in [(20, 80), (300, 10), (550, 80)] {
            let res = unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(pack_client(cx, cy))) };
            assert_eq!(res.0, HTTRANSPARENT as isize, "air ({cx}, {cy}) must be HTTRANSPARENT");
        }

        // Inside Dock pill -> explicit HTCLIENT (1), and WM_MOUSEACTIVATE -> MA_NOACTIVATE (3).
        let hit = unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(pack_client(300, 80))) };
        assert_eq!(hit.0, HTCLIENT as isize, "pill center must be HTCLIENT");
        let ma = unsafe { SendMessageW(hwnd, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(LPARAM(0))) };
        assert_eq!(ma.0, MA_NOACTIVATE as isize, "Dock must never steal activation");

        // Destroy HWND while `subclass` is still live -> exercises WM_NCDESTROY single-reclaim path,
        // followed by Drop (must not double-free or panic).
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        drop(subclass);
    }

    #[test]
    fn hidden_dock_nchittest_returns_httransparent_everywhere_including_bottom_edge() {
        use windows::Win32::Graphics::Gdi::ClientToScreen;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HTCLIENT, SendMessageW, WINDOW_STYLE, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows_core::w;

        const SS_NOTIFY: u32 = 0x0100;
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-hidden-hittest"),
                WINDOW_STYLE(WS_POPUP.0 | SS_NOTIFY),
                100,
                100,
                600,
                132,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let regions = InteractiveHitRegions::with_regions(&[RectPx::new(150, 40, 450, 126)]);
        let subclass =
            ClickThroughSubclass::install(hwnd.0 as isize, regions.clone()).expect("install");

        let pack_client = |cx: i32, cy: i32| -> LPARAM {
            let mut pt = POINT { x: cx, y: cy };
            unsafe {
                assert!(ClientToScreen(hwnd, &mut pt).as_bool());
            }
            let packed = ((pt.y as i16 as u16 as usize) << 16) | (pt.x as i16 as u16 as usize);
            LPARAM(packed as isize)
        };

        // Visible state: pill center is interactive (`HTCLIENT`).
        let visible_hit =
            unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(pack_client(300, 90))) };
        assert_eq!(visible_hit.0, HTCLIENT as isize);

        // Hidden state (`click_through_all = true`): EVERY pixel across the entire Dock HWND
        // (including former pill center AND the bottom 4px edge!) MUST return HTTRANSPARENT (-1).
        regions.set_click_through_all(true);
        for (cx, cy) in [
            (0, 0),
            (300, 90),
            (300, 125),
            (0, 131),
            (300, 128),
            (300, 130),
            (300, 131),
            (599, 131),
        ] {
            let res =
                unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(pack_client(cx, cy))) };
            assert_eq!(
                res.0, HTTRANSPARENT as isize,
                "hidden Dock must return HTTRANSPARENT at ({cx}, {cy})"
            );
        }

        // Also verify cleared regions with `click_through_all = false` still returns HTTRANSPARENT everywhere.
        regions.clear();
        regions.set_click_through_all(false);
        for (cx, cy) in [(300, 90), (300, 128), (300, 131)] {
            let res =
                unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(pack_client(cx, cy))) };
            assert_eq!(res.0, HTTRANSPARENT as isize);
        }

        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        drop(subclass);
    }

    #[test]
    fn live_hwnd_menu_surface_subclass_and_click_through_ex_style() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, SendMessageW,
            WINDOW_STYLE, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
            WS_POPUP,
        };
        use windows_core::w;

        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-menusurface"),
                WINDOW_STYLE(WS_POPUP.0),
                40,
                40,
                400,
                28,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };
        let raw = hwnd.0 as isize;
        crate::configure_shell_overlay_window(raw).expect("configure_shell_overlay_window");
        let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        assert_ne!(ex & WS_EX_LAYERED.0, 0, "WS_EX_LAYERED must be set");
        assert_eq!(ex & WS_EX_TRANSPARENT.0, 0, "WS_EX_TRANSPARENT must be cleared");

        let clicks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let clicks_cb = Arc::clone(&clicks);
        let sub = MenuSurfaceSubclass::install(
            raw,
            false,
            Some(Arc::new(move |_, _, _| {
                clicks_cb.fetch_add(1, Ordering::Relaxed);
            })),
            None,
        )
        .expect("MenuSurfaceSubclass::install");

        let ht = unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(LPARAM(0))) };
        assert_eq!(ht.0, HTCLIENT as isize);
        let ma = unsafe { SendMessageW(hwnd, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(LPARAM(0))) };
        assert_eq!(ma.0, MA_NOACTIVATE as isize);
        let _ = unsafe { SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(LPARAM(0))) };
        assert_eq!(clicks.load(Ordering::Relaxed), 1);

        crate::sync_window_click_through_ex_style(raw, true).expect("enable click-through");
        assert_ne!(
            (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32) & WS_EX_TRANSPARENT.0,
            0
        );
        crate::sync_window_click_through_ex_style(raw, false).expect("disable click-through");
        assert_eq!(
            (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32) & WS_EX_TRANSPARENT.0,
            0
        );

        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        drop(sub);
    }

    #[test]
    fn contains_point_falls_back_lock_free_when_writer_holds_lock() {
        let regions = InteractiveHitRegions::with_regions(&[RectPx::new(100, 50, 500, 120)]);
        // Hold write lock actively to simulate concurrent writer contention.
        let _write_guard = regions.regions.write().expect("write lock");

        // Must NOT deadlock: falls back immediately to the lock-free atomic bounding box.
        assert!(regions.contains_point(250, 80));
        assert!(!regions.contains_point(50, 80));
        assert!(!regions.contains_point(250, 20));
    }

    #[test]
    fn drag_threshold_uses_axis_aligned_8dip_boundary_across_dpi_scales() {
        assert_eq!(DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP, 8.0);
        for (scale, max_within_px) in [(1.0_f32, 8_i32), (1.25, 10), (1.5, 12), (2.0, 16)] {
            // Exactly 8.0 DIP along X, Y, or both axes stays within threshold (<= 8.0 DIP).
            assert!(!exceeds_drag_threshold(max_within_px, 0, scale));
            assert!(!exceeds_drag_threshold(-max_within_px, 0, scale));
            assert!(!exceeds_drag_threshold(0, max_within_px, scale));
            assert!(!exceeds_drag_threshold(max_within_px, max_within_px, scale));
            // 1px past 8.0 DIP on either axis exceeds threshold (> 8.0 DIP).
            assert!(exceeds_drag_threshold(max_within_px + 1, 0, scale));
            assert!(exceeds_drag_threshold(-(max_within_px + 1), 0, scale));
            assert!(exceeds_drag_threshold(0, max_within_px + 1, scale));
            assert!(exceeds_drag_threshold(0, -(max_within_px + 1), scale));
        }
    }

    #[test]
    fn dock_450ms_long_press_fires_when_held_still_and_cancels_on_drag() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_STYLE, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows_core::w;

        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-longpress"),
                WINDOW_STYLE(WS_POPUP.0 | 0x0100),
                0,
                0,
                600,
                128,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
        let events_cb = Arc::clone(&events);
        let regions = InteractiveHitRegions::with_regions(&[RectPx::new(100, 40, 500, 120)]);
        let sub = ClickThroughSubclass::install_with_events(
            hwnd.0 as isize,
            regions,
            false,
            Some(Arc::new(move |ev| {
                events_cb.lock().expect("lock").push(ev);
            })),
        )
        .expect("install_with_events");

        let pack_client = |cx: i32, cy: i32| -> LPARAM {
            let packed = ((cy as i16 as u16 as usize) << 16) | (cx as i16 as u16 as usize);
            LPARAM(packed as isize)
        };

        // 1. Hold still and fire 450ms timer -> LongPress event emitted!
        unsafe {
            let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(pack_client(220, 80)));
            let _ = SendMessageW(
                hwnd,
                WM_TIMER,
                Some(WPARAM(DOCK_LONG_PRESS_TIMER_ID)),
                Some(LPARAM(0)),
            );
            let _ = SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(pack_client(220, 80)));
        }

        {
            let recorded = events.lock().expect("lock");
            assert!(
                recorded
                    .iter()
                    .any(|e| matches!(e, DockSurfaceEvent::PointerDown { client_x_px: 220, client_y_px: 80, .. })),
                "expected PointerDown: {recorded:?}"
            );
            assert!(
                recorded.iter().any(|e| matches!(
                    e,
                    DockSurfaceEvent::LongPress {
                        client_x_px: 220,
                        client_y_px: 80,
                        held_ms,
                        ..
                    } if *held_ms >= u64::from(DOCK_LONG_PRESS_MS)
                )),
                "expected LongPress: {recorded:?}"
            );
        }

        // 2. Press and drag > 8 DIP -> timer firing must NOT emit LongPress!
        events.lock().expect("lock").clear();
        unsafe {
            let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(pack_client(220, 80)));
            let _ = SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(1)), Some(pack_client(280, 80)));
            let _ = SendMessageW(
                hwnd,
                WM_TIMER,
                Some(WPARAM(DOCK_LONG_PRESS_TIMER_ID)),
                Some(LPARAM(0)),
            );
            let _ = SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(pack_client(280, 80)));
        }

        {
            let recorded = events.lock().expect("lock");
            assert!(
                !recorded.iter().any(|e| matches!(e, DockSurfaceEvent::LongPress { .. })),
                "dragged press must cancel LongPress: {recorded:?}"
            );
            assert!(
                recorded
                    .iter()
                    .any(|e| matches!(e, DockSurfaceEvent::PointerUp { dragged: true, .. })),
                "expected PointerUp(dragged: true): {recorded:?}"
            );
        }

        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        drop(sub);
    }

    #[test]
    fn decode_utf16_helpers_truncate_at_nul_and_respect_bounds() {
        let with_nul: Vec<u16> = "ImmersiveColorSet\0trailing".encode_utf16().collect();
        assert_eq!(decode_utf16_nul_truncated(&with_nul), "ImmersiveColorSet");
        assert_eq!(decode_utf16_nul_truncated(&[0u16, b'a' as u16]), "");
        assert_eq!(decode_utf16_nul_truncated(&[]), "");

        let no_nul: Vec<u16> = "VisualEffects".encode_utf16().collect();
        assert_eq!(decode_utf16_nul_truncated(&no_nul), "VisualEffects");

        // SAFETY: Null pointer and bounded stack slices are valid inputs for the helper.
        unsafe {
            assert_eq!(decode_utf16_ptr_bounded(std::ptr::null(), 16), None);
            assert_eq!(decode_utf16_ptr_bounded(with_nul.as_ptr(), 0), None);
            assert_eq!(
                decode_utf16_ptr_bounded(with_nul.as_ptr(), 64),
                Some("ImmersiveColorSet".to_string())
            );
            assert_eq!(
                decode_utf16_ptr_bounded(with_nul.as_ptr(), 9),
                Some("Immersive".to_string())
            );
            let empty_nul = [0u16];
            assert_eq!(decode_utf16_ptr_bounded(empty_nul.as_ptr(), 8), None);
        }
    }

    #[test]
    fn dock_wm_dropfiles_decodes_paths_and_client_coords() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::System::Memory::{GHND, GlobalAlloc, GlobalLock, GlobalUnlock};
        use windows::Win32::UI::Shell::DROPFILES;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_STYLE, WS_EX_ACCEPTFILES,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows_core::{BOOL, w};

        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-dropfiles"),
                WINDOW_STYLE(WS_POPUP.0 | 0x0100),
                0,
                0,
                600,
                128,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
        let events_cb = Arc::clone(&events);
        let sub = ClickThroughSubclass::install_with_events(
            hwnd.0 as isize,
            InteractiveHitRegions::new(),
            true,
            Some(Arc::new(move |ev| {
                events_cb.lock().expect("lock").push(ev);
            })),
        )
        .expect("install_with_events");

        assert!(sub.is_file_drop_enabled());
        let ex = unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::GWL_EXSTYLE,
            ) as u32
        };
        assert_ne!(ex & WS_EX_ACCEPTFILES.0, 0, "DragAcceptFiles must set WS_EX_ACCEPTFILES");

        // Construct a Win32 DROPFILES HDROP block with 2 UTF-16 paths and drop point (240, 88).
        let mut wide_files: Vec<u16> = Vec::new();
        for path in ["C:\\temp\\alpha.txt", "C:\\temp\\beta.pdf"] {
            wide_files.extend(path.encode_utf16());
            wide_files.push(0);
        }
        wide_files.push(0); // double-NUL terminator

        let header_bytes = size_of::<DROPFILES>();
        let total_bytes = header_bytes + wide_files.len() * size_of::<u16>();
        let hdrop_mem = unsafe { GlobalAlloc(GHND, total_bytes) }.expect("GlobalAlloc");
        assert!(!hdrop_mem.is_invalid());
        unsafe {
            let mem = GlobalLock(hdrop_mem) as *mut u8;
            assert!(!mem.is_null());
            let df = DROPFILES {
                pFiles: header_bytes as u32,
                pt: POINT { x: 240, y: 88 },
                fNC: BOOL(0),
                fWide: BOOL(1),
            };
            std::ptr::write(mem as *mut DROPFILES, df);
            std::ptr::copy_nonoverlapping(
                wide_files.as_ptr() as *const u8,
                mem.add(header_bytes),
                wide_files.len() * size_of::<u16>(),
            );
            let _ = GlobalUnlock(hdrop_mem);

            // `WM_DROPFILES` handler calls `DragFinish(hdrop)` which frees `hdrop_mem`.
            let _ = SendMessageW(
                hwnd,
                WM_DROPFILES,
                Some(WPARAM(hdrop_mem.0 as usize)),
                Some(LPARAM(0)),
            );
        }

        let recorded = events.lock().expect("lock");
        assert_eq!(recorded.len(), 1);
        match &recorded[0] {
            DockSurfaceEvent::DropFiles(ev) => {
                assert_eq!(
                    ev.paths,
                    vec![
                        PathBuf::from("C:\\temp\\alpha.txt"),
                        PathBuf::from("C:\\temp\\beta.pdf")
                    ]
                );
                assert_eq!(ev.client_x_px, 240);
                assert_eq!(ev.client_y_px, 88);
                assert!(ev.dpi_scale > 0.0);
                assert!((ev.client_x_dip - (240.0 / ev.dpi_scale)).abs() < 0.01);
                assert!((ev.client_y_dip - (88.0 / ev.dpi_scale)).abs() < 0.01);
            }
            other => panic!("expected DropFiles event, got {other:?}"),
        }

        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        drop(sub);
    }

    #[test]
    fn menu_surface_wheel_capture_drag_alt_and_setting_change() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_STYLE, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows_core::w;

        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-menu-events"),
                WINDOW_STYLE(WS_POPUP.0),
                100,
                0,
                800,
                28,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let events = Arc::new(Mutex::new(Vec::<MenuSurfaceEvent>::new()));
        let events_cb = Arc::clone(&events);
        let sub = MenuSurfaceSubclass::install_with_events(
            hwnd.0 as isize,
            false,
            None,
            None,
            Some(Arc::new(move |ev| {
                events_cb.lock().expect("lock").push(ev);
            })),
        )
        .expect("MenuSurfaceSubclass::install_with_events");
        sub.set_capture_on_left_down(true);

        // 1. WM_MOUSEWHEEL (+120 delta) -> forwarded cleanly with screen & client coords.
        let wheel_wp = WPARAM(((120_i16 as u16 as usize) << 16) | MK_CONTROL_MASK);
        let wheel_lp = LPARAM((((14_i16 as u16 as usize) << 16) | (250_i16 as u16 as usize)) as isize);
        unsafe {
            let _ = SendMessageW(hwnd, WM_MOUSEWHEEL, Some(wheel_wp), Some(wheel_lp));
        }

        // 2. Press-drag-release capture across window bounds.
        let press_lp = LPARAM((((10_i16 as u16 as usize) << 16) | (40_i16 as u16 as usize)) as isize);
        let drag_lp = LPARAM((((160_i16 as u16 as usize) << 16) | (50_i16 as u16 as usize)) as isize);
        unsafe {
            let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(MK_LBUTTON_MASK)), Some(press_lp));
            assert!(sub.is_drag_capturing());
            let _ = SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(MK_LBUTTON_MASK)), Some(drag_lp));
            let _ = SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(drag_lp));
            assert!(!sub.is_drag_capturing());
        }

        // 3. Live VK_MENU transitions via WM_SYSKEYDOWN / WM_SYSKEYUP.
        unsafe {
            let _ = SendMessageW(hwnd, WM_SYSKEYDOWN, Some(WPARAM(VK_MENU.0 as usize)), Some(LPARAM(0)));
            let _ = SendMessageW(hwnd, WM_SYSKEYUP, Some(WPARAM(VK_MENU.0 as usize)), Some(LPARAM(0)));
        }

        // 4. WM_SETTINGCHANGE(SPI_SETCLIENTAREAANIMATION) -> Reduce Motion signal.
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_SETTINGCHANGE,
                Some(WPARAM(SPI_SETCLIENTAREAANIMATION.0 as usize)),
                Some(LPARAM(0)),
            );
        }

        let recorded = events.lock().expect("lock");
        assert!(
            recorded.iter().any(|e| matches!(
                e,
                MenuSurfaceEvent::MouseWheel {
                    delta: 120,
                    screen_x: 250,
                    screen_y: 14,
                    modifiers,
                    ..
                } if modifiers.ctrl
            )),
            "expected MouseWheel: {recorded:?}"
        );
        assert!(
            recorded.iter().any(|e| matches!(
                e,
                MenuSurfaceEvent::MouseMove {
                    client_x: 50,
                    client_y: 160,
                    left_button_down: true,
                    ..
                }
            )),
            "expected captured MouseMove below MenuBar: {recorded:?}"
        );
        assert!(
            recorded.iter().any(|e| matches!(
                e,
                MenuSurfaceEvent::MouseUp {
                    client_x: 50,
                    client_y: 160,
                    ..
                }
            )),
            "expected MouseUp release: {recorded:?}"
        );
        assert!(
            recorded
                .iter()
                .any(|e| matches!(e, MenuSurfaceEvent::AltKeyChanged { alt_down: true })),
            "expected AltKeyChanged(true): {recorded:?}"
        );
        assert!(
            recorded
                .iter()
                .any(|e| matches!(e, MenuSurfaceEvent::AltKeyChanged { alt_down: false })),
            "expected AltKeyChanged(false): {recorded:?}"
        );
        assert!(
            recorded.iter().any(|e| matches!(
                e,
                MenuSurfaceEvent::SettingChange(sc)
                    if sc.kind == SettingChangeKind::ClientAreaAnimation && sc.affects_reduce_motion()
            )),
            "expected SettingChange(ClientAreaAnimation): {recorded:?}"
        );

        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        drop(sub);
    }

    #[test]
    fn setting_change_detects_reduce_transparency_broadcasts() {
        let color_set = SettingChangeEvent {
            action: 0,
            area: Some("ImmersiveColorSet".into()),
            kind: SettingChangeKind::Other(0),
        };
        assert!(color_set.affects_reduce_transparency());

        let high_contrast = SettingChangeEvent {
            action: 0x0043,
            area: None,
            kind: SettingChangeKind::Other(0x0043),
        };
        assert!(high_contrast.affects_reduce_transparency());

        let visual_fx = SettingChangeEvent {
            action: 0,
            area: Some("VisualEffects".into()),
            kind: SettingChangeKind::Other(0),
        };
        assert!(visual_fx.affects_reduce_transparency());

        let unrelated = SettingChangeEvent {
            action: 0x002F,
            area: Some("Environment".into()),
            kind: SettingChangeKind::WorkArea,
        };
        assert!(!unrelated.affects_reduce_transparency());
    }

    #[test]
    fn setting_change_detects_spi_setanimation_client_area_windowmetrics_and_generic_broadcast() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_STYLE, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows_core::w;

        // 1. Pure classification matrix for `SettingChangeEvent::from_raw` / `affects_window_animations`.
        let client_area = SettingChangeEvent::from_raw(SPI_SETCLIENTAREAANIMATION.0, None);
        assert_eq!(client_area.kind, SettingChangeKind::ClientAreaAnimation);
        assert!(client_area.affects_window_animations());
        assert!(client_area.affects_reduce_motion());

        let min_animate = SettingChangeEvent::from_raw(SPI_SETANIMATION.0, None);
        assert_eq!(min_animate.kind, SettingChangeKind::WindowAnimation);
        assert!(min_animate.affects_window_animations());
        assert!(min_animate.affects_reduce_motion());

        let ui_effects = SettingChangeEvent::from_raw(SPI_SETUIEFFECTS.0, None);
        assert!(ui_effects.affects_window_animations());
        assert!(ui_effects.affects_reduce_motion());

        let window_metrics = SettingChangeEvent::from_raw(0, Some("WindowMetrics".into()));
        assert!(window_metrics.affects_window_animations());
        assert!(window_metrics.affects_reduce_motion());

        let generic_zero = SettingChangeEvent::from_raw(0, None);
        assert!(generic_zero.affects_window_animations());
        assert!(generic_zero.affects_reduce_motion());

        let generic_empty = SettingChangeEvent::from_raw(0, Some(String::new()));
        assert!(generic_empty.affects_window_animations());

        let visual_fx = SettingChangeEvent::from_raw(0, Some("VisualEffects".into()));
        assert!(visual_fx.affects_window_animations());

        let color_set = SettingChangeEvent::from_raw(0, Some("ImmersiveColorSet".into()));
        assert!(!color_set.affects_window_animations());
        assert!(color_set.affects_reduce_transparency());

        let env_change = SettingChangeEvent::from_raw(0, Some("Environment".into()));
        assert!(!env_change.affects_window_animations());

        let work_area = SettingChangeEvent::from_raw(SPI_SETWORKAREA.0, None);
        assert_eq!(work_area.kind, SettingChangeKind::WorkArea);
        assert!(!work_area.affects_window_animations());

        // 2. Live `MenuSurfaceSubclass` `WM_SETTINGCHANGE` broadcast dispatch.
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("shell-compositor-test-settingchange-anim"),
                WINDOW_STYLE(WS_POPUP.0),
                0,
                0,
                400,
                28,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let received = Arc::new(Mutex::new(Vec::<SettingChangeEvent>::new()));
        let received_cb = Arc::clone(&received);
        let sub = MenuSurfaceSubclass::install_with_events(
            hwnd.0 as isize,
            false,
            None,
            None,
            Some(Arc::new(move |ev| {
                if let MenuSurfaceEvent::SettingChange(sc) = ev {
                    received_cb.lock().expect("lock").push(sc);
                }
            })),
        )
        .expect("MenuSurfaceSubclass::install_with_events");

        let window_metrics_utf16: Vec<u16> = "WindowMetrics\0".encode_utf16().collect();
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_SETTINGCHANGE,
                Some(WPARAM(SPI_SETANIMATION.0 as usize)),
                Some(LPARAM(0)),
            );
            let _ = SendMessageW(
                hwnd,
                WM_SETTINGCHANGE,
                Some(WPARAM(SPI_SETCLIENTAREAANIMATION.0 as usize)),
                Some(LPARAM(0)),
            );
            let _ = SendMessageW(
                hwnd,
                WM_SETTINGCHANGE,
                Some(WPARAM(0)),
                Some(LPARAM(window_metrics_utf16.as_ptr() as isize)),
            );
            let _ = SendMessageW(hwnd, WM_SETTINGCHANGE, Some(WPARAM(0)), Some(LPARAM(0)));
        }

        let events = received.lock().expect("lock");
        assert_eq!(events.len(), 4, "expected 4 WM_SETTINGCHANGE events: {events:?}");
        assert_eq!(events[0].kind, SettingChangeKind::WindowAnimation);
        assert!(events[0].affects_window_animations() && events[0].affects_reduce_motion());
        assert_eq!(events[1].kind, SettingChangeKind::ClientAreaAnimation);
        assert!(events[1].affects_window_animations() && events[1].affects_reduce_motion());
        assert_eq!(events[2].area.as_deref(), Some("WindowMetrics"));
        assert!(events[2].affects_window_animations() && events[2].affects_reduce_motion());
        assert_eq!(events[3].action, 0);
        assert_eq!(events[3].area, None);
        assert!(events[3].affects_window_animations() && events[3].affects_reduce_motion());

        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        drop(sub);
    }

    #[test]
    fn dock_and_menubar_wm_mouseactivate_unconditionally_return_ma_noactivate_while_spotlight_activates()
    {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HTCAPTION, MA_ACTIVATE, SendMessageW, WINDOW_STYLE,
            WS_EX_APPWINDOW, WS_POPUP,
        };
        use windows_core::w;

        let hinstance = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };

        // 1. Dock: `configure_shell_overlay_window` + `ClickThroughSubclass`.
        let dock_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("STATIC"),
                w!("shell-compositor-test-dock-ma"),
                WINDOW_STYLE(WS_POPUP.0 | 0x0100),
                100,
                600,
                500,
                80,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW dock")
        };
        let dock_raw = dock_hwnd.0 as isize;
        crate::configure_shell_overlay_window(dock_raw).expect("configure_shell_overlay_window");
        assert!(crate::has_window_no_activate_ex_style(dock_raw));
        let dock_sub = ClickThroughSubclass::install(
            dock_raw,
            InteractiveHitRegions::with_regions(&[RectPx::new(0, 0, 500, 80)]),
        )
        .expect("ClickThroughSubclass::install");

        // 2. MenuBar: `configure_menubar_overlay_window` + `MenuSurfaceSubclass(allow_activate=false)`.
        let menubar_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("STATIC"),
                w!("shell-compositor-test-menubar-ma"),
                WINDOW_STYLE(WS_POPUP.0 | 0x0100),
                0,
                0,
                800,
                28,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW menubar")
        };
        let mb_raw = menubar_hwnd.0 as isize;
        crate::configure_menubar_overlay_window(mb_raw).expect("configure_menubar_overlay_window");
        assert!(crate::has_window_no_activate_ex_style(mb_raw));
        let mb_sub = MenuSurfaceSubclass::install(mb_raw, false, None, None)
            .expect("MenuSurfaceSubclass::install menubar");
        assert!(!mb_sub.allows_activate());

        // 3. Spotlight / AppsLauncher: `configure_spotlight_window` + `MenuSurfaceSubclass(allow_activate=true)`.
        let spotlight_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("STATIC"),
                w!("shell-compositor-test-spotlight-ma"),
                WINDOW_STYLE(WS_POPUP.0 | 0x0100),
                200,
                200,
                600,
                400,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW spotlight")
        };
        let sp_raw = spotlight_hwnd.0 as isize;
        crate::configure_spotlight_window(sp_raw).expect("configure_spotlight_window");
        assert!(!crate::has_window_no_activate_ex_style(sp_raw));
        let sp_sub = MenuSurfaceSubclass::install(sp_raw, true, None, None)
            .expect("MenuSurfaceSubclass::install spotlight");
        assert!(sp_sub.allows_activate());

        let lparams = [
            LPARAM(0),
            LPARAM((((WM_LBUTTONDOWN as usize) << 16) | (HTCLIENT as usize)) as isize),
            LPARAM((((WM_RBUTTONDOWN as usize) << 16) | (HTCLIENT as usize)) as isize),
            LPARAM((((WM_LBUTTONDOWN as usize) << 16) | (HTCAPTION as usize)) as isize),
        ];
        for lp in lparams {
            let dock_res =
                unsafe { SendMessageW(dock_hwnd, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(lp)) };
            assert_eq!(
                dock_res.0, MA_NOACTIVATE as isize,
                "Dock must unconditionally return MA_NOACTIVATE for lparam=0x{:x}",
                lp.0
            );
            let mb_res =
                unsafe { SendMessageW(menubar_hwnd, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(lp)) };
            assert_eq!(
                mb_res.0, MA_NOACTIVATE as isize,
                "MenuBar must unconditionally return MA_NOACTIVATE for lparam=0x{:x}",
                lp.0
            );
        }

        // Spotlight must preserve normal activation semantics (`DefSubclassProc` -> `MA_ACTIVATE`).
        let sp_lp = LPARAM((((WM_LBUTTONDOWN as usize) << 16) | (HTCLIENT as usize)) as isize);
        let sp_res =
            unsafe { SendMessageW(spotlight_hwnd, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(sp_lp)) };
        assert_eq!(
            sp_res.0, MA_ACTIVATE as isize,
            "Spotlight (allow_activate = true) must preserve normal click activation"
        );

        unsafe {
            let _ = DestroyWindow(spotlight_hwnd);
            let _ = DestroyWindow(menubar_hwnd);
            let _ = DestroyWindow(dock_hwnd);
        }
        drop(sp_sub);
        drop(mb_sub);
        drop(dock_sub);
    }
}
