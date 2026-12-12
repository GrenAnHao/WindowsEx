use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, IsWindow, PostMessageW, SWP_NOMOVE, SWP_NOSIZE, WINDOWPOS,
};

use super::geometry::RectPx;

pub(super) const WM_INPUT_MSG: u32 = 0x00FF;
pub(super) const RAW_MOUSE_MOVE_ABSOLUTE_FLAG: u16 = 0x0001;

pub(super) const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
pub(super) const MK_LBUTTON_MASK: usize = 0x0001;
pub(super) const MK_RBUTTON_MASK: usize = 0x0002;
pub(super) const MK_SHIFT_MASK: usize = 0x0004;
pub(super) const MK_CONTROL_MASK: usize = 0x0008;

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


/// Unique monotonically increasing subclass ID generator (`"SHCT"` base).
pub(super) static NEXT_SUBCLASS_ID: AtomicUsize = AtomicUsize::new(0x5348_4354);

// ---------------------------------------------------------------------------
// Lock-free cross-monitor reposition & DPI-sync reentrancy guards
// ---------------------------------------------------------------------------

pub(super) const HWND_GUARD_SLOTS: usize = 32;

pub(super) struct HwndGuardSlot {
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

pub(super) struct HwndGuardTable {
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

pub(super) static REPOSITION_GUARDS: HwndGuardTable = HwndGuardTable::new();
pub(super) static DPI_SYNC_GUARDS: HwndGuardTable = HwndGuardTable::new();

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
        self.dpi_seq.store(s.wrapping_add(1), Ordering::Relaxed);
        std::sync::atomic::fence(Ordering::Release);
        self.dpi_x.store(pending.dpi_x, Ordering::Relaxed);
        self.dpi_y.store(pending.dpi_y, Ordering::Relaxed);
        match pending.suggested_rect {
            Some(r) => {
                self.rect_left.store(r.left, Ordering::Relaxed);
                self.rect_top.store(r.top, Ordering::Relaxed);
                self.rect_right.store(r.right, Ordering::Relaxed);
                self.rect_bottom.store(r.bottom, Ordering::Relaxed);
                self.has_suggested_rect.store(true, Ordering::Relaxed);
            }
            None => {
                self.has_suggested_rect.store(false, Ordering::Relaxed);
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
        let mut spins = 0u32;
        loop {
            let s1 = self.dpi_seq.load(Ordering::Acquire);
            if (s1 & 1) != 0 {
                spins = spins.saturating_add(1);
                if spins <= 32 {
                    std::hint::spin_loop();
                } else {
                    std::thread::yield_now();
                }
                continue;
            }
            let dpi_x = self.dpi_x.load(Ordering::Relaxed);
            let dpi_y = self.dpi_y.load(Ordering::Relaxed);
            let suggested_rect = if self.has_suggested_rect.load(Ordering::Relaxed) {
                Some(RectPx::new(
                    self.rect_left.load(Ordering::Relaxed),
                    self.rect_top.load(Ordering::Relaxed),
                    self.rect_right.load(Ordering::Relaxed),
                    self.rect_bottom.load(Ordering::Relaxed),
                ))
            } else {
                None
            };
            std::sync::atomic::fence(Ordering::Acquire);
            let s2 = self.dpi_seq.load(Ordering::Relaxed);
            if s1 == s2 {
                return Some(PendingDpiReposition {
                    dpi_x,
                    dpi_y,
                    suggested_rect,
                });
            }
            spins = spins.saturating_add(1);
            if spins <= 32 {
                std::hint::spin_loop();
            } else {
                std::thread::yield_now();
            }
        }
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
        self.geom_seq.store(s.wrapping_add(1), Ordering::Relaxed);
        std::sync::atomic::fence(Ordering::Release);
        let already_dirty = self.geom_dirty.load(Ordering::Acquire);
        if !already_dirty {
            self.has_pos.store(false, Ordering::Relaxed);
            self.has_size.store(false, Ordering::Relaxed);
        }
        if let Some((x, y)) = pos_px {
            self.pos_x.store(x, Ordering::Relaxed);
            self.pos_y.store(y, Ordering::Relaxed);
            self.has_pos.store(true, Ordering::Relaxed);
        }
        if let Some((w, h)) = size_px {
            self.size_w.store(w, Ordering::Relaxed);
            self.size_h.store(h, Ordering::Relaxed);
            self.has_size.store(true, Ordering::Relaxed);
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
        let mut spins = 0u32;
        loop {
            let s1 = self.geom_seq.load(Ordering::Acquire);
            if (s1 & 1) != 0 {
                spins = spins.saturating_add(1);
                if spins <= 32 {
                    std::hint::spin_loop();
                } else {
                    std::thread::yield_now();
                }
                continue;
            }
            let pos_px = if self.has_pos.load(Ordering::Relaxed) {
                Some((
                    self.pos_x.load(Ordering::Relaxed),
                    self.pos_y.load(Ordering::Relaxed),
                ))
            } else {
                None
            };
            let size_px = if self.has_size.load(Ordering::Relaxed) {
                Some((
                    self.size_w.load(Ordering::Relaxed),
                    self.size_h.load(Ordering::Relaxed),
                ))
            } else {
                None
            };
            std::sync::atomic::fence(Ordering::Acquire);
            let s2 = self.geom_seq.load(Ordering::Relaxed);
            if s1 == s2 {
                return Some(PendingGeometryChange { pos_px, size_px });
            }
            spins = spins.saturating_add(1);
            if spins <= 32 {
                std::hint::spin_loop();
            } else {
                std::thread::yield_now();
            }
        }
    }

    /// Returns `true` if an unconsumed geometry update is waiting in this slot.
    #[inline]
    pub fn has_pending_geometry_change(&self) -> bool {
        self.geom_dirty.load(Ordering::Acquire)
    }
}

#[derive(Debug, Default)]
pub(super) struct AtomicOptionalRectPx {
    writer: AtomicBool,
    seq: AtomicU64,
    valid: AtomicBool,
    left: AtomicI32,
    top: AtomicI32,
    right: AtomicI32,
    bottom: AtomicI32,
}

impl AtomicOptionalRectPx {
    pub(super) const fn new() -> Self {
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

    pub(super) fn store(&self, rect: Option<RectPx>) {
        while self
            .writer
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            std::hint::spin_loop();
        }
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s.wrapping_add(1), Ordering::Relaxed);
        std::sync::atomic::fence(Ordering::Release);
        match rect {
            Some(r) => {
                self.left.store(r.left, Ordering::Relaxed);
                self.top.store(r.top, Ordering::Relaxed);
                self.right.store(r.right, Ordering::Relaxed);
                self.bottom.store(r.bottom, Ordering::Relaxed);
                self.valid.store(true, Ordering::Relaxed);
            }
            None => {
                self.valid.store(false, Ordering::Relaxed);
            }
        }
        self.seq.store(s.wrapping_add(2), Ordering::Release);
        self.writer.store(false, Ordering::Release);
    }

    #[inline]
    pub(super) fn load(&self) -> Option<RectPx> {
        let mut spins = 0u32;
        loop {
            let s1 = self.seq.load(Ordering::Acquire);
            if (s1 & 1) != 0 {
                spins = spins.saturating_add(1);
                if spins <= 32 {
                    std::hint::spin_loop();
                } else {
                    std::thread::yield_now();
                }
                continue;
            }
            let rect = if self.valid.load(Ordering::Relaxed) {
                Some(RectPx::new(
                    self.left.load(Ordering::Relaxed),
                    self.top.load(Ordering::Relaxed),
                    self.right.load(Ordering::Relaxed),
                    self.bottom.load(Ordering::Relaxed),
                ))
            } else {
                None
            };
            std::sync::atomic::fence(Ordering::Acquire);
            let s2 = self.seq.load(Ordering::Relaxed);
            if s1 == s2 {
                return rect;
            }
            spins = spins.saturating_add(1);
            if spins <= 32 {
                std::hint::spin_loop();
            } else {
                std::thread::yield_now();
            }
        }
    }
}

pub(super) fn decode_wm_dpichanged(wparam: WPARAM, lparam: LPARAM) -> PendingDpiReposition {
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

pub(super) fn decode_wm_windowpos(lparam: LPARAM) -> PendingGeometryChange {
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
pub(super) fn normalize_client_rect_for_hwnd(hwnd: HWND, rect: RectPx) -> RectPx {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn pending_dpi_slot_and_atomic_rect_seqlock_never_yield_torn_snapshots() {
        let slot = Arc::new(PendingDpiSlot::new());
        let rect_slot = Arc::new(AtomicOptionalRectPx::new());
        let stop = Arc::new(AtomicBool::new(false));

        let writer_slot = Arc::clone(&slot);
        let writer_rect = Arc::clone(&rect_slot);
        let writer_stop = Arc::clone(&stop);
        let writer = std::thread::spawn(move || {
            for i in 1..=20_000_i32 {
                let dpi = if i % 2 == 0 { 96_u32 } else { 144_u32 };
                let r = RectPx::new(i, i + 10, i + 200, i + 300);
                writer_slot.record_dpi_change(PendingDpiReposition {
                    dpi_x: dpi,
                    dpi_y: dpi,
                    suggested_rect: Some(r),
                });
                writer_slot.record_geometry_change(Some((i, i * 2)), Some((i + 50, i + 80)));
                writer_rect.store(Some(r));
            }
            writer_stop.store(true, Ordering::Release);
        });

        let mut observed_dpi = 0usize;
        let mut observed_rect = 0usize;
        while !stop.load(Ordering::Acquire) || observed_dpi == 0 {
            if let Some(snap) = slot.take_pending_dpi_change() {
                assert_eq!(snap.dpi_x, snap.dpi_y);
                assert!(snap.dpi_x == 96 || snap.dpi_x == 144);
                let rc = snap.suggested_rect.expect("rect present");
                assert_eq!(rc.top - rc.left, 10);
                assert_eq!(rc.right - rc.left, 200);
                assert_eq!(rc.bottom - rc.left, 300);
                let expected_dpi = if rc.left % 2 == 0 { 96 } else { 144 };
                assert_eq!(snap.dpi_x, expected_dpi, "torn DPI vs rect snapshot");
                observed_dpi += 1;
            }
            if let Some(geom) = slot.take_pending_geometry_change()
                && let (Some((px, py)), Some((sx, sy))) = (geom.pos_px, geom.size_px)
            {
                assert_eq!(py, px * 2);
                assert_eq!(sy - sx, 30);
            }
            if let Some(rc) = rect_slot.load() {
                assert_eq!(rc.top - rc.left, 10);
                assert_eq!(rc.right - rc.left, 200);
                assert_eq!(rc.bottom - rc.left, 300);
                observed_rect += 1;
            }
        }
        writer.join().expect("writer thread");
        assert!(observed_dpi > 0 && observed_rect > 0);
    }
}

