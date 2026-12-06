use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, RwLock, TryLockError};

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, EndPaint, PAINTSTRUCT, ScreenToClient, ValidateRect,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LBUTTON, VK_MENU, VK_RBUTTON,
    VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

use super::guards::{MK_CONTROL_MASK, MK_LBUTTON_MASK, MK_RBUTTON_MASK, MK_SHIFT_MASK};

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
pub(super) struct AtomicHitCache {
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
    pub(super) regions: Arc<RwLock<Vec<RectPx>>>,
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
pub(super) fn is_vk_down_live(vk: VIRTUAL_KEY) -> bool {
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

/// Returns `true` when the primary left mouse button (`VK_LBUTTON`) is physically held down
/// (`(GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) != 0`).
#[inline]
pub fn is_left_mouse_button_down() -> bool {
    // SAFETY: `GetAsyncKeyState` is a read-only async key state query.
    unsafe { ((GetAsyncKeyState(i32::from(VK_LBUTTON.0)) as u16) & 0x8000) != 0 }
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
pub(super) fn modifiers_from_mouse_wparam(wparam_low: usize) -> PointerModifiers {
    PointerModifiers {
        alt: is_alt_key_down(),
        ctrl: (wparam_low & MK_CONTROL_MASK) != 0 || is_vk_down_live(VK_CONTROL),
        shift: (wparam_low & MK_SHIFT_MASK) != 0 || is_vk_down_live(VK_SHIFT),
        left_button: (wparam_low & MK_LBUTTON_MASK) != 0 || is_vk_down_live(VK_LBUTTON),
        right_button: (wparam_low & MK_RBUTTON_MASK) != 0 || is_vk_down_live(VK_RBUTTON),
    }
}

#[inline]
pub(super) fn client_to_screen_px(hwnd: HWND, cx: i32, cy: i32) -> (i32, i32) {
    let mut pt = POINT { x: cx, y: cy };
    // SAFETY: `hwnd` is the active window receiving the message.
    if unsafe { ClientToScreen(hwnd, &mut pt).as_bool() } {
        (pt.x, pt.y)
    } else {
        (cx, cy)
    }
}

#[inline]
pub(super) fn screen_to_client_px(hwnd: HWND, sx: i32, sy: i32) -> (i32, i32) {
    let mut pt = POINT { x: sx, y: sy };
    // SAFETY: `hwnd` is the active window receiving the message.
    if unsafe { ScreenToClient(hwnd, &mut pt).as_bool() } {
        (pt.x, pt.y)
    } else {
        (sx, sy)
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

