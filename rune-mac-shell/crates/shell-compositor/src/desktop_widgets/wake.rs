//! Lock-free UI-thread wakeup handle, hit regions, and `WS_EX_TRANSPARENT` sync for desktop widgets.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, PostMessageW};

use crate::hit_test::{InteractiveHitRegions, RectPx, sync_cursor_screen_point};
use crate::window_style::{sync_window_click_through_ex_style, sync_window_noactivate_ex_style};

pub const WM_APP_DESKTOP_WIDGETS_SYNC: u32 = 0x8000 + 0x58;

#[inline]
fn sanitize_dpi(dpi: f32) -> f32 { if dpi.is_finite() && dpi >= 0.5 { dpi } else { 1.0 } }

#[derive(Clone, Debug, PartialEq)]
pub struct DesktopWidgetsSurfaceTarget {
    pub visible: bool, pub rect_px: RectPx, pub hit_rects_dip: Vec<[f32; 4]>,
    pub reduce_transparency: bool, pub force_zorder_check: bool,
}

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
        let (hit_regions, editable_regions) = (InteractiveHitRegions::new(), InteractiveHitRegions::new());
        hit_regions.set_click_through_all(true);
        editable_regions.set_click_through_all(true);
        Self {
            hwnd: Arc::new(AtomicIsize::new(0)), sync_pending: Arc::new(AtomicBool::new(false)),
            zorder_dirty: Arc::new(AtomicBool::new(false)), dpi_scale_bits: Arc::new(AtomicU32::new(sanitize_dpi(initial_dpi).to_bits())),
            desired_target: Arc::new(Mutex::new(None)), hit_regions, editable_regions,
            visible: Arc::new(AtomicBool::new(false)), origin_x_px: Arc::new(AtomicI32::new(0)), origin_y_px: Arc::new(AtomicI32::new(0)),
            pressed_buttons: Arc::new(AtomicU8::new(0)), keyboard_focus_active: Arc::new(AtomicBool::new(false)),
            click_through_applied: Arc::new(AtomicBool::new(true)), click_through_exit_seq: Arc::new(AtomicU64::new(0)),
            click_through_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn bind_hwnd(&self, hwnd: isize, dpi_scale: f32) {
        self.hwnd.store(hwnd, Ordering::Release);
        if dpi_scale.is_finite() && dpi_scale >= 0.5 { self.dpi_scale_bits.store(dpi_scale.to_bits(), Ordering::Release); }
    }

    #[inline] pub fn hwnd(&self) -> isize { self.hwnd.load(Ordering::Acquire) }
    #[inline] pub fn cached_dpi_scale(&self) -> f32 { sanitize_dpi(f32::from_bits(self.dpi_scale_bits.load(Ordering::Acquire))) }
    #[inline] pub(crate) fn hit_regions(&self) -> InteractiveHitRegions { self.hit_regions.clone() }
    #[inline] pub(crate) fn editable_regions(&self) -> InteractiveHitRegions { self.editable_regions.clone() }
    #[inline] pub fn is_keyboard_focus_active(&self) -> bool { self.keyboard_focus_active.load(Ordering::Acquire) }
    #[inline] pub(crate) fn set_keyboard_focus_active(&self, active: bool) { self.keyboard_focus_active.store(active, Ordering::Release); }
    #[inline] pub fn is_expected_visible(&self) -> bool { self.visible.load(Ordering::Acquire) }
    #[inline] pub fn is_pointer_pressed(&self) -> bool { self.pressed_buttons.load(Ordering::Acquire) != 0 }

    /// Restores `WS_EX_NOACTIVATE` on the desktop widget surface once inline note editing ends.
    pub fn release_keyboard_focus(&self) {
        self.keyboard_focus_active.store(false, Ordering::Release);
        let hwnd = self.hwnd.load(Ordering::Acquire);
        if hwnd != 0 { let _ = sync_window_noactivate_ex_style(hwnd, true); }
    }

    #[inline]
    pub(crate) fn set_surface_bounds_visible(&self, visible: bool, ox: i32, oy: i32) {
        self.origin_x_px.store(ox, Ordering::Release);
        self.origin_y_px.store(oy, Ordering::Release);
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
        if down { self.pressed_buttons.fetch_or(mask, Ordering::AcqRel); } else { self.pressed_buttons.fetch_and(!mask, Ordering::AcqRel); }
    }

    #[inline] pub(crate) fn clear_pressed_buttons(&self) { self.pressed_buttons.store(0, Ordering::Release); }

    /// Returns `true` when visible and `(screen_x, screen_y)` hits a widget card or stack indicator.
    #[inline]
    pub fn contains_screen_point(&self, screen_x: i32, screen_y: i32) -> bool {
        if !self.visible.load(Ordering::Acquire) { return false; }
        let cx = screen_x.saturating_sub(self.origin_x_px.load(Ordering::Acquire));
        let cy = screen_y.saturating_sub(self.origin_y_px.load(Ordering::Acquire));
        self.hit_regions.contains_point(cx, cy)
    }

    pub(crate) fn set_click_through_forced(&self, click_through: bool) {
        let _guard = self.click_through_lock.lock().unwrap_or_else(|e| e.into_inner());
        let hwnd = self.hwnd.load(Ordering::Acquire);
        if hwnd == 0 || sync_window_click_through_ex_style(hwnd, click_through).is_ok() {
            self.click_through_applied.store(click_through, Ordering::Release);
        }
        if click_through { self.click_through_exit_seq.fetch_add(1, Ordering::AcqRel); }
    }

    /// Non-blocking UI-thread `WM_NCHITTEST` exit path enabling `WS_EX_TRANSPARENT` immediately.
    pub(crate) fn try_enable_click_through_nonblocking(&self) {
        let hwnd = self.hwnd.load(Ordering::Acquire);
        if hwnd == 0 { return; }
        let Ok(_guard) = self.click_through_lock.try_lock() else { return; };
        if !self.click_through_applied.load(Ordering::Acquire) && sync_window_click_through_ex_style(hwnd, true).is_ok() {
            self.click_through_applied.store(true, Ordering::Release);
            self.click_through_exit_seq.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Synchronizes `WS_EX_TRANSPARENT` deterministically from `cursor_opt` and `mouse_button_down`.
    pub fn sync_click_through_for_cursor(&self, cursor_opt: Option<(i32, i32)>, mouse_button_down: bool, force_click_through: bool) -> bool {
        self.sync_click_through_impl(cursor_opt, mouse_button_down, force_click_through, false)
    }

    /// Synchronizes `WS_EX_TRANSPARENT` for the background poller, double-checking live coordinates on races.
    pub fn sync_click_through_from_live_cursor(&self, cursor_opt: Option<(i32, i32)>, mouse_button_down: bool, force_click_through: bool) -> bool {
        self.sync_click_through_impl(cursor_opt, mouse_button_down, force_click_through, true)
    }

    fn compute_click_through(&self, visible: bool, force: bool, down: bool, prev_applied: bool, hits: bool) -> bool {
        if !visible || force { true } else if down && self.is_pointer_pressed() { false } else if down && prev_applied { true } else { !hits }
    }

    fn sync_click_through_impl(&self, cursor_opt: Option<(i32, i32)>, mouse_button_down: bool, force_click_through: bool, recheck_live: bool) -> bool {
        if self.hwnd.load(Ordering::Acquire) == 0 { return false; }
        let seq_before = self.click_through_exit_seq.load(Ordering::Acquire);
        if !mouse_button_down { self.clear_pressed_buttons(); }
        let is_visible = self.visible.load(Ordering::Acquire);
        let cursor_hits = is_visible && !force_click_through && cursor_opt.is_some_and(|(x, y)| self.contains_screen_point(x, y));
        let prev_applied = self.click_through_applied.load(Ordering::Acquire);
        let mut final_ct = self.compute_click_through(is_visible, force_click_through, mouse_button_down, prev_applied, cursor_hits);

        if prev_applied != final_ct {
            let _guard = self.click_through_lock.lock().unwrap_or_else(|e| e.into_inner());
            let hwnd_now = self.hwnd.load(Ordering::Acquire);
            if hwnd_now == 0 { return false; }
            if !mouse_button_down { self.clear_pressed_buttons(); }
            let applied_now = self.click_through_applied.load(Ordering::Acquire);
            let mut want_now = self.compute_click_through(self.visible.load(Ordering::Acquire), force_click_through, mouse_button_down, applied_now, !final_ct);
            if !want_now && !(mouse_button_down && self.is_pointer_pressed()) && recheck_live
                && self.click_through_exit_seq.load(Ordering::Acquire) != seq_before
                && !sync_cursor_screen_point().is_some_and(|(x, y)| self.contains_screen_point(x, y))
            {
                want_now = true;
            }
            if applied_now != want_now && sync_window_click_through_ex_style(hwnd_now, want_now).is_ok() {
                self.click_through_applied.store(want_now, Ordering::Release);
                final_ct = want_now;
            } else {
                final_ct = self.click_through_applied.load(Ordering::Acquire);
            }
        }
        !final_ct
    }

    pub fn publish_target(&self, mut target: DesktopWidgetsSurfaceTarget) {
        if let Ok(mut guard) = self.desired_target.lock() {
            if let Some(prev) = guard.take() { target.force_zorder_check |= prev.force_zorder_check; }
            *guard = Some(target);
        }
        let _ = self.post_sync();
    }

    pub fn request_zorder_reanchor(&self) {
        self.zorder_dirty.store(true, Ordering::Release);
        let _ = self.post_sync();
    }

    pub fn requeue_pending(&self, target: Option<DesktopWidgetsSurfaceTarget>, zorder_dirty: bool) {
        if zorder_dirty { self.zorder_dirty.store(true, Ordering::Release); }
        if let Some(t) = target && let Ok(mut guard) = self.desired_target.lock() && guard.is_none() { *guard = Some(t); }
        let _ = self.post_sync();
    }

    pub fn post_sync(&self) -> bool {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw == 0 || unsafe { !IsWindow(Some(HWND(raw as *mut _))).as_bool() } { return false; }
        if self.sync_pending.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() { return false; }
        // SAFETY: `IsWindow` validated `raw`; `PostMessageW` is non-blocking.
        let ok = unsafe { PostMessageW(Some(HWND(raw as *mut _)), WM_APP_DESKTOP_WIDGETS_SYNC, WPARAM(0), LPARAM(0)) }.is_ok();
        if !ok { self.sync_pending.store(false, Ordering::Release); }
        ok
    }

    pub fn take_pending(&self) -> (Option<DesktopWidgetsSurfaceTarget>, bool) {
        (self.desired_target.lock().ok().and_then(|mut g| g.take()), self.zorder_dirty.swap(false, Ordering::AcqRel))
    }
}

/// Posts an asynchronous Z-order verification wake to `hwnd`.
pub fn post_desktop_widgets_zorder_sync(hwnd: isize) -> bool {
    if hwnd == 0 { return false; }
    let hwnd_win = HWND(hwnd as *mut _);
    // SAFETY: `IsWindow` validates `hwnd_win` before posting asynchronously.
    unsafe { IsWindow(Some(hwnd_win)).as_bool() && PostMessageW(Some(hwnd_win), WM_APP_DESKTOP_WIDGETS_SYNC, WPARAM(1), LPARAM(0)).is_ok() }
}
