//! Lock-free UI-thread wakeup handle, shared hit-region bounds, and cross-process
//! `WS_EX_TRANSPARENT` synchronization for the desktop widgets canvas.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, PostMessageW};

use crate::hit_test::{InteractiveHitRegions, RectPx, sync_cursor_screen_point};
use crate::window_style::{sync_window_click_through_ex_style, sync_window_noactivate_ex_style};

/// Coalesced `WM_APP` message posted to the desktop-widgets UI HWND so all Win32 `SetWindowPos`,
/// `ShowWindow`, and DComp surface mutations execute strictly on the owning UI thread.
pub const WM_APP_DESKTOP_WIDGETS_SYNC: u32 = 0x8000 + 0x58;

/// Desired visibility, geometry, and interactive hit state published lock-free from any controller thread.
#[derive(Clone, Debug, PartialEq)]
pub struct DesktopWidgetsSurfaceTarget {
    pub visible: bool,
    pub rect_px: RectPx,
    pub hit_rects_dip: Vec<[f32; 4]>,
    pub reduce_transparency: bool,
    pub force_zorder_check: bool,
}

/// Lock-free / wait-free UI-thread wakeup & click-through handle decoupling background widget
/// workers and the cursor poller from controller Mutexes.
#[derive(Clone)]
pub struct DesktopWidgetsSurfaceWakeHandle {
    hwnd: Arc<AtomicIsize>,
    pub(super) sync_pending: Arc<AtomicBool>,
    pub(super) zorder_dirty: Arc<AtomicBool>,
    pub(super) dpi_scale_bits: Arc<AtomicU32>,
    desired_target: Arc<Mutex<Option<DesktopWidgetsSurfaceTarget>>>,
    hit_regions: InteractiveHitRegions,
    editable_regions: InteractiveHitRegions,
    visible: Arc<AtomicBool>,
    origin_x_px: Arc<AtomicI32>,
    origin_y_px: Arc<AtomicI32>,
    pressed_buttons: Arc<AtomicU8>,
    keyboard_focus_active: Arc<AtomicBool>,
    click_through_applied: Arc<AtomicBool>,
    click_through_exit_seq: Arc<AtomicU64>,
    click_through_lock: Arc<Mutex<()>>,
}

impl DesktopWidgetsSurfaceWakeHandle {
    /// Creates an unbound handle seeded with `initial_dpi` scale.
    pub fn new(initial_dpi: f32) -> Self {
        let safe_dpi = if initial_dpi.is_finite() && initial_dpi >= 0.5 {
            initial_dpi
        } else {
            1.0
        };
        let hit_regions = InteractiveHitRegions::new();
        hit_regions.set_click_through_all(true);
        let editable_regions = InteractiveHitRegions::new();
        editable_regions.set_click_through_all(true);
        Self {
            hwnd: Arc::new(AtomicIsize::new(0)),
            sync_pending: Arc::new(AtomicBool::new(false)),
            zorder_dirty: Arc::new(AtomicBool::new(false)),
            dpi_scale_bits: Arc::new(AtomicU32::new(safe_dpi.to_bits())),
            desired_target: Arc::new(Mutex::new(None)),
            hit_regions,
            editable_regions,
            visible: Arc::new(AtomicBool::new(false)),
            origin_x_px: Arc::new(AtomicI32::new(0)),
            origin_y_px: Arc::new(AtomicI32::new(0)),
            pressed_buttons: Arc::new(AtomicU8::new(0)),
            keyboard_focus_active: Arc::new(AtomicBool::new(false)),
            click_through_applied: Arc::new(AtomicBool::new(true)),
            click_through_exit_seq: Arc::new(AtomicU64::new(0)),
            click_through_lock: Arc::new(Mutex::new(())),
        }
    }

    /// Binds the live `desktop_widgets` `HWND` and initial DPI scale on window creation.
    pub fn bind_hwnd(&self, hwnd: isize, dpi_scale: f32) {
        self.hwnd.store(hwnd, Ordering::Release);
        if dpi_scale.is_finite() && dpi_scale >= 0.5 {
            self.dpi_scale_bits.store(dpi_scale.to_bits(), Ordering::Release);
        }
    }

    /// Returns the bound `HWND` (`0` if unbound or destroyed).
    #[inline]
    pub fn hwnd(&self) -> isize {
        self.hwnd.load(Ordering::Acquire)
    }

    /// Returns the latest atomic DPI scale reported by Win32 `WM_DPICHANGED` / creation.
    #[inline]
    pub fn cached_dpi_scale(&self) -> f32 {
        let s = f32::from_bits(self.dpi_scale_bits.load(Ordering::Acquire));
        if s.is_finite() && s >= 0.5 { s } else { 1.0 }
    }

    #[inline]
    pub(crate) fn hit_regions(&self) -> InteractiveHitRegions {
        self.hit_regions.clone()
    }

    #[inline]
    pub(crate) fn editable_regions(&self) -> InteractiveHitRegions {
        self.editable_regions.clone()
    }

    /// Returns `true` when an inline desktop widget editor currently permits Win32 keyboard focus.
    #[inline]
    pub fn is_keyboard_focus_active(&self) -> bool {
        self.keyboard_focus_active.load(Ordering::Acquire)
    }

    #[inline]
    pub(crate) fn set_keyboard_focus_active(&self, active: bool) {
        self.keyboard_focus_active.store(active, Ordering::Release);
    }

    /// Restores `WS_EX_NOACTIVATE` on the desktop widget surface once inline note editing ends.
    pub fn release_keyboard_focus(&self) {
        self.keyboard_focus_active.store(false, Ordering::Release);
        let hwnd = self.hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            let _ = sync_window_noactivate_ex_style(hwnd, true);
        }
    }

    #[inline]
    pub(crate) fn set_surface_bounds_visible(&self, visible: bool, origin_x_px: i32, origin_y_px: i32) {
        self.origin_x_px.store(origin_x_px, Ordering::Release);
        self.origin_y_px.store(origin_y_px, Ordering::Release);
        self.visible.store(visible, Ordering::Release);
    }

    #[inline]
    pub(crate) fn on_hwnd_destroyed(&self) {
        self.hwnd.store(0, Ordering::Release);
        self.visible.store(false, Ordering::Release);
        self.pressed_buttons.store(0, Ordering::Release);
        self.keyboard_focus_active.store(false, Ordering::Release);
        self.click_through_applied.store(true, Ordering::Release);
    }

    #[inline]
    pub(crate) fn set_button_pressed(&self, mask: u8, down: bool) {
        if down {
            self.pressed_buttons.fetch_or(mask, Ordering::AcqRel);
        } else {
            self.pressed_buttons.fetch_and(!mask, Ordering::AcqRel);
        }
    }

    #[inline]
    pub(crate) fn clear_pressed_buttons(&self) {
        self.pressed_buttons.store(0, Ordering::Release);
    }

    /// Returns `true` when this surface is currently expected to be visible on screen.
    #[inline]
    pub fn is_expected_visible(&self) -> bool {
        self.visible.load(Ordering::Acquire)
    }

    /// Returns `true` while a pointer button pressed inside a widget card has not yet been released.
    #[inline]
    pub fn is_pointer_pressed(&self) -> bool {
        self.pressed_buttons.load(Ordering::Acquire) != 0
    }

    /// Returns `true` when the widget surface is visible and physical screen `(screen_x, screen_y)`
    /// lies inside an active interactive widget card or visible Smart Stack dot strip.
    #[inline]
    pub fn contains_screen_point(&self, screen_x: i32, screen_y: i32) -> bool {
        if !self.visible.load(Ordering::Acquire) {
            return false;
        }
        let cx = screen_x.saturating_sub(self.origin_x_px.load(Ordering::Acquire));
        let cy = screen_y.saturating_sub(self.origin_y_px.load(Ordering::Acquire));
        self.hit_regions.contains_point(cx, cy)
    }

    pub(crate) fn set_click_through_forced(&self, click_through: bool) {
        let _guard = self
            .click_through_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let hwnd = self.hwnd.load(Ordering::Acquire);
        if hwnd == 0 || sync_window_click_through_ex_style(hwnd, click_through).is_ok() {
            self.click_through_applied.store(click_through, Ordering::Release);
        }
        if click_through {
            self.click_through_exit_seq.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Non-blocking UI-thread `WM_NCHITTEST` exit path: immediately enables `WS_EX_TRANSPARENT`
    /// when the cursor leaves all interactive widget rects so desktop clicks pass through with 0 ms lag.
    pub(crate) fn try_enable_click_through_nonblocking(&self) {
        let hwnd = self.hwnd.load(Ordering::Acquire);
        if hwnd == 0 {
            return;
        }
        let Ok(_guard) = self.click_through_lock.try_lock() else {
            return;
        };
        if !self.click_through_applied.load(Ordering::Acquire)
            && sync_window_click_through_ex_style(hwnd, true).is_ok()
        {
            self.click_through_applied.store(true, Ordering::Release);
            self.click_through_exit_seq.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Synchronizes `WS_EX_TRANSPARENT` deterministically from `cursor_opt` and `mouse_button_down`.
    pub fn sync_click_through_for_cursor(
        &self,
        cursor_opt: Option<(i32, i32)>,
        mouse_button_down: bool,
        force_click_through: bool,
    ) -> bool {
        self.sync_click_through_impl(cursor_opt, mouse_button_down, force_click_through, false)
    }

    /// Synchronizes `WS_EX_TRANSPARENT` for the background cursor poller, double-checking live cursor
    /// coordinates under lock if `WM_NCHITTEST` concurrently re-enabled click-through mid-tick.
    pub fn sync_click_through_from_live_cursor(
        &self,
        cursor_opt: Option<(i32, i32)>,
        mouse_button_down: bool,
        force_click_through: bool,
    ) -> bool {
        self.sync_click_through_impl(cursor_opt, mouse_button_down, force_click_through, true)
    }

    fn sync_click_through_impl(
        &self,
        cursor_opt: Option<(i32, i32)>,
        mouse_button_down: bool,
        force_click_through: bool,
        recheck_live_on_exit_race: bool,
    ) -> bool {
        let hwnd = self.hwnd.load(Ordering::Acquire);
        if hwnd == 0 {
            return false;
        }
        let seq_before = self.click_through_exit_seq.load(Ordering::Acquire);
        if !mouse_button_down {
            self.clear_pressed_buttons();
        }
        let is_visible = self.visible.load(Ordering::Acquire);
        let pointer_pressed_inside = mouse_button_down && self.is_pointer_pressed();
        let cursor_hits = is_visible
            && !force_click_through
            && cursor_opt.is_some_and(|(sx, sy)| self.contains_screen_point(sx, sy));
        let prev_applied = self.click_through_applied.load(Ordering::Acquire);
        let mut final_click_through = if !is_visible || force_click_through {
            true
        } else if pointer_pressed_inside {
            false
        } else if mouse_button_down && prev_applied {
            true
        } else {
            !cursor_hits
        };

        if prev_applied != final_click_through {
            let _guard = self
                .click_through_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let hwnd_now = self.hwnd.load(Ordering::Acquire);
            if hwnd_now == 0 {
                return false;
            }
            if !mouse_button_down {
                self.clear_pressed_buttons();
            }
            let visible_now = self.visible.load(Ordering::Acquire);
            let pressed_now = mouse_button_down && self.is_pointer_pressed();
            let applied_now = self.click_through_applied.load(Ordering::Acquire);
            let mut want_now = if !visible_now || force_click_through {
                true
            } else if pressed_now {
                false
            } else if mouse_button_down && applied_now {
                true
            } else {
                final_click_through
            };

            if !want_now
                && !pressed_now
                && recheck_live_on_exit_race
                && self.click_through_exit_seq.load(Ordering::Acquire) != seq_before
            {
                let live_hit = sync_cursor_screen_point()
                    .is_some_and(|(lx, ly)| self.contains_screen_point(lx, ly));
                if !live_hit {
                    want_now = true;
                }
            }

            if applied_now != want_now
                && sync_window_click_through_ex_style(hwnd_now, want_now).is_ok()
            {
                self.click_through_applied.store(want_now, Ordering::Release);
                final_click_through = want_now;
            } else {
                final_click_through = self.click_through_applied.load(Ordering::Acquire);
            }
        }

        !final_click_through
    }

    /// Publishes the latest desired surface state without blocking on Win32 `SendMessage` and posts [`WM_APP_DESKTOP_WIDGETS_SYNC`].
    pub fn publish_target(&self, mut target: DesktopWidgetsSurfaceTarget) {
        if let Ok(mut guard) = self.desired_target.lock() {
            if let Some(prev) = guard.take() {
                target.force_zorder_check |= prev.force_zorder_check;
            }
            *guard = Some(target);
        }
        let _ = self.post_sync();
    }

    /// Marks desktop Z-order dirty and posts an asynchronous UI-thread reconciliation tick.
    pub fn request_zorder_reanchor(&self) {
        self.zorder_dirty.store(true, Ordering::Release);
        let _ = self.post_sync();
    }

    /// Restores unconsumed pending state after a transient re-entrancy defer (`TryLockError::WouldBlock`).
    pub fn requeue_pending(&self, target: Option<DesktopWidgetsSurfaceTarget>, zorder_dirty: bool) {
        if zorder_dirty {
            self.zorder_dirty.store(true, Ordering::Release);
        }
        if let Some(t) = target
            && let Ok(mut guard) = self.desired_target.lock()
            && guard.is_none()
        {
            *guard = Some(t);
        }
        let _ = self.post_sync();
    }

    /// Coalesces and posts [`WM_APP_DESKTOP_WIDGETS_SYNC`] asynchronously to the widget `HWND`.
    pub fn post_sync(&self) -> bool {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return false;
        }
        let hwnd_win = HWND(raw as *mut _);
        // SAFETY: `IsWindow` safely validates any HWND value before posting.
        if unsafe { !IsWindow(Some(hwnd_win)).as_bool() } {
            return false;
        }
        if self
            .sync_pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        // SAFETY: `hwnd_win` passed `IsWindow`; `PostMessageW` never blocks across threads.
        let ok = unsafe {
            PostMessageW(Some(hwnd_win), WM_APP_DESKTOP_WIDGETS_SYNC, WPARAM(0), LPARAM(0))
        }
        .is_ok();
        if !ok {
            self.sync_pending.store(false, Ordering::Release);
        }
        ok
    }

    /// Atomically takes the pending target snapshot and `zorder_dirty` flag on the UI thread.
    pub fn take_pending(&self) -> (Option<DesktopWidgetsSurfaceTarget>, bool) {
        let zorder_dirty = self.zorder_dirty.swap(false, Ordering::AcqRel);
        let target = self.desired_target.lock().ok().and_then(|mut g| g.take());
        (target, zorder_dirty)
    }
}

/// Posts a lightweight asynchronous Z-order verification wake to the desktop-widgets `HWND` (safe from any thread).
pub fn post_desktop_widgets_zorder_sync(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let hwnd_win = HWND(hwnd as *mut _);
    // SAFETY: `IsWindow` validates `hwnd_win` before posting asynchronously.
    unsafe {
        if !IsWindow(Some(hwnd_win)).as_bool() {
            return false;
        }
        PostMessageW(Some(hwnd_win), WM_APP_DESKTOP_WIDGETS_SYNC, WPARAM(1), LPARAM(0)).is_ok()
    }
}
