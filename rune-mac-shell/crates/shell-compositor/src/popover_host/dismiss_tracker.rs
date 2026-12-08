//! Outside-click dismiss geometry, rising-edge state machine, and shared hook options/state.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindow};

use crate::hit_test::RectPx;
use crate::window_style::get_hwnd_dpi_scale;

/// Samples live high-bit physical key state (`0x8000`) for `vk`.
///
/// NEVER checks LSB `0x0001` ("pressed since previous call") which can fire stale events.
#[inline]
pub(super) fn is_vk_high_bit_down(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: `GetAsyncKeyState` is read-only and thread-safe.
    unsafe { (GetAsyncKeyState(i32::from(vk.0)) as u16 & 0x8000) != 0 }
}

/// Queries the current live physical screen bounding box of `hwnd` via `GetWindowRect`.
pub fn get_window_rect_px(hwnd: isize) -> Option<RectPx> {
    if hwnd == 0 {
        return None;
    }
    let hwnd_win = HWND(hwnd as *mut _);
    let mut rc = RECT::default();
    // SAFETY: `IsWindow` validates `hwnd_win` before calling `GetWindowRect`.
    unsafe {
        if IsWindow(Some(hwnd_win)).as_bool() && GetWindowRect(hwnd_win, &mut rc).is_ok() {
            let rect = RectPx::new(rc.left, rc.top, rc.right, rc.bottom);
            if !rect.is_empty() {
                return Some(rect);
            }
        }
    }
    None
}

/// Converts a logical DIP rectangle (`[x, y, width, height]`) relative to an owner window's
/// physical screen rectangle (`GetWindowRect(owner_hwnd)`) into a physical screen [`RectPx`].
#[inline]
pub fn local_dip_rect_to_screen_px(
    owner_window_rect_px: RectPx,
    local_dip: [f32; 4],
    dpi_scale: f32,
) -> RectPx {
    let local_px = RectPx::from_dip(
        local_dip[0],
        local_dip[1],
        local_dip[2],
        local_dip[3],
        dpi_scale,
    );
    RectPx::new(
        owner_window_rect_px.left + local_px.left,
        owner_window_rect_px.top + local_px.top,
        owner_window_rect_px.left + local_px.right,
        owner_window_rect_px.top + local_px.bottom,
    )
}

/// Pure hit-test helper deciding whether a click at physical screen coordinate `(screen_x, screen_y)`
/// should dismiss a popover bounded by `popover_rect_px` (ignoring clicks inside an optional
/// `grace_rect_px` such as the active MenuBar or Dock trigger button).
#[inline]
pub const fn should_dismiss_outside_click(
    screen_x: i32,
    screen_y: i32,
    popover_rect_px: RectPx,
    grace_rect_px: Option<RectPx>,
) -> bool {
    if popover_rect_px.contains(screen_x, screen_y) {
        return false;
    }
    if let Some(grace) = grace_rect_px
        && grace.contains(screen_x, screen_y)
    {
        return false;
    }
    true
}

/// Pure hit-test helper deciding whether a click at physical screen coordinate `(screen_x, screen_y)`
/// lies strictly outside both `popover_rect_px` and every active trigger button rect in
/// `active_trigger_rects_px`.
#[inline]
pub fn should_dismiss_outside_click_rects(
    screen_x: i32,
    screen_y: i32,
    popover_rect_px: RectPx,
    active_trigger_rects_px: &[RectPx],
) -> bool {
    should_dismiss_outside_click_any_rect(
        screen_x,
        screen_y,
        &[popover_rect_px],
        active_trigger_rects_px,
    )
}

/// Multi-card outside-click helper checking whether `(screen_x, screen_y)` lies strictly outside
/// every rectangle in `popover_rects_px` (e.g., parent menu card + cascading submenu card) and
/// every rectangle in `active_trigger_rects_px`.
#[inline]
pub fn should_dismiss_outside_click_any_rect(
    screen_x: i32,
    screen_y: i32,
    popover_rects_px: &[RectPx],
    active_trigger_rects_px: &[RectPx],
) -> bool {
    if popover_rects_px
        .iter()
        .any(|rect| rect.contains(screen_x, screen_y))
    {
        return false;
    }
    if active_trigger_rects_px
        .iter()
        .any(|rect| rect.contains(screen_x, screen_y))
    {
        return false;
    }
    true
}

/// Decision returned by [`PopoverDismissTracker::evaluate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverDismissAction {
    /// Keep the popover open (still awaiting initial release, no new rising edge, or click
    /// landed inside `PopoverWindow` or its active trigger button).
    KeepOpen,
    /// A new press rising edge landed strictly outside both `PopoverWindow` and its active
    /// trigger button(s).
    Dismiss,
}

/// Strict rising-edge ("release then press again") state machine for `PopoverWindow` dismissal.
///
/// - On open, `wait_initial_release` starts `true` with the live high-bit (`0x8000`) states of
///   `VK_LBUTTON` and `VK_RBUTTON`.
/// - While `wait_initial_release == true`, NEVER dismisses — ONLY when BOTH left and right
///   buttons are observed released (`!left_down && !right_down`) does `wait_initial_release`
///   transition to `false` (syncing `prev_left_down = false`, `prev_right_down = false`).
/// - Once `wait_initial_release == false`, ONLY a genuine new rising edge
///   (`(left_down && !prev_left_down) || (right_down && !prev_right_down)`) tests cursor bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopoverDismissTracker {
    pub wait_initial_release: bool,
    pub prev_left_down: bool,
    pub prev_right_down: bool,
}

impl PopoverDismissTracker {
    /// Initializes a new tracker on popover open from live high-bit (`0x8000`) button states.
    #[inline]
    pub const fn new(initial_left_down: bool, initial_right_down: bool) -> Self {
        Self {
            wait_initial_release: true,
            prev_left_down: initial_left_down,
            prev_right_down: initial_right_down,
        }
    }

    /// Initializes a new tracker by sampling live `GetAsyncKeyState` high bits (`0x8000` only).
    pub fn from_live_buttons() -> Self {
        Self::new(
            is_vk_high_bit_down(VK_LBUTTON),
            is_vk_high_bit_down(VK_RBUTTON),
        )
    }

    /// Returns `true` while still awaiting full release of the opening press.
    #[inline]
    pub const fn is_waiting_initial_release(&self) -> bool {
        self.wait_initial_release
    }

    /// Evaluates one live button-state observation against `popover_rect_px` and
    /// `active_trigger_rects_px`.
    ///
    /// Pass `cursor_px = Some((x, y))` from physical `GetCursorPos` whenever a rising edge may
    /// occur (or `None` during pure release-sync transitions).
    pub fn evaluate(
        &mut self,
        left_down: bool,
        right_down: bool,
        cursor_px: Option<(i32, i32)>,
        popover_rect_px: RectPx,
        active_trigger_rects_px: &[RectPx],
    ) -> PopoverDismissAction {
        self.evaluate_multi(
            left_down,
            right_down,
            cursor_px,
            &[popover_rect_px],
            active_trigger_rects_px,
        )
    }

    /// Multi-card variant of [`Self::evaluate`] treating all `popover_rects_px` (such as a parent
    /// menu card and its open cascading submenu card) as interior popover surfaces.
    pub fn evaluate_multi(
        &mut self,
        left_down: bool,
        right_down: bool,
        cursor_px: Option<(i32, i32)>,
        popover_rects_px: &[RectPx],
        active_trigger_rects_px: &[RectPx],
    ) -> PopoverDismissAction {
        if self.wait_initial_release {
            if !left_down && !right_down {
                self.wait_initial_release = false;
                self.prev_left_down = false;
                self.prev_right_down = false;
            } else {
                self.prev_left_down = left_down;
                self.prev_right_down = right_down;
            }
            return PopoverDismissAction::KeepOpen;
        }

        let rising_edge =
            (left_down && !self.prev_left_down) || (right_down && !self.prev_right_down);
        self.prev_left_down = left_down;
        self.prev_right_down = right_down;

        if !rising_edge {
            return PopoverDismissAction::KeepOpen;
        }

        let Some((screen_x, screen_y)) = cursor_px else {
            return PopoverDismissAction::KeepOpen;
        };

        if should_dismiss_outside_click_any_rect(
            screen_x,
            screen_y,
            popover_rects_px,
            active_trigger_rects_px,
        ) {
            PopoverDismissAction::Dismiss
        } else {
            PopoverDismissAction::KeepOpen
        }
    }

    /// Convenience wrapper for a single optional active trigger rectangle.
    #[inline]
    pub fn evaluate_single_trigger(
        &mut self,
        left_down: bool,
        right_down: bool,
        cursor_px: Option<(i32, i32)>,
        popover_rect_px: RectPx,
        active_trigger_rect_px: Option<RectPx>,
    ) -> PopoverDismissAction {
        match active_trigger_rect_px {
            Some(trigger) => {
                self.evaluate(left_down, right_down, cursor_px, popover_rect_px, &[trigger])
            }
            None => self.evaluate(left_down, right_down, cursor_px, popover_rect_px, &[]),
        }
    }
}

/// Live HWND and button-geometry target resolved dynamically via `GetWindowRect` on each rising edge.
#[derive(Debug, Clone)]
pub struct PopoverDismissTarget {
    /// `PopoverWindow` HWND queried live via `GetWindowRect` (falls back to `fallback_popover_rect_px`).
    pub popover_hwnd: isize,
    /// Cached physical screen rect used if `popover_hwnd == 0` or `GetWindowRect` fails.
    pub fallback_popover_rect_px: RectPx,
    /// Additional physical screen rects considered inside the popover (e.g. an open submenu card
    /// and pointer bridge corridor) when `popover_hwnd` has transparent margins.
    pub extra_popover_rects_px: Vec<RectPx>,
    /// `MenuBar` or `Dock` HWND queried live via `GetWindowRect` to compute active trigger screen rects.
    pub trigger_owner_hwnd: isize,
    /// Active trigger button rect(s) in `trigger_owner_hwnd`'s logical DIPs (`[x, y, w, h]`).
    pub trigger_local_rects_dip: Vec<[f32; 4]>,
    /// Cached physical screen trigger rect(s) used when `trigger_owner_hwnd == 0` or `GetWindowRect` fails.
    pub fallback_trigger_rects_px: Vec<RectPx>,
}

impl PopoverDismissTarget {
    /// Creates a fallback-only target from static physical rectangles (useful in unit tests).
    pub fn from_rects(popover_rect_px: RectPx, grace_rect_px: Option<RectPx>) -> Self {
        Self {
            popover_hwnd: 0,
            fallback_popover_rect_px: popover_rect_px,
            extra_popover_rects_px: Vec::new(),
            trigger_owner_hwnd: 0,
            trigger_local_rects_dip: Vec::new(),
            fallback_trigger_rects_px: grace_rect_px.into_iter().collect(),
        }
    }

    /// Attaches additional interior popover physical screen rects (such as an open cascading submenu
    /// card + bridge corridor) while leaving transparent margins dismissible.
    #[inline]
    pub fn with_extra_popover_rects(mut self, rects: Vec<RectPx>) -> Self {
        self.extra_popover_rects_px = rects;
        self
    }

    /// Resolves live physical screen rects from `GetWindowRect(popover_hwnd)` and
    /// `GetWindowRect(trigger_owner_hwnd)` with safe fallbacks.
    pub fn resolve_physical_rects(&self) -> (RectPx, Vec<RectPx>) {
        let popover_rect =
            get_window_rect_px(self.popover_hwnd).unwrap_or(self.fallback_popover_rect_px);

        let trigger_rects = if !self.trigger_local_rects_dip.is_empty()
            && let Some(owner_rect) = get_window_rect_px(self.trigger_owner_hwnd)
        {
            let scale = get_hwnd_dpi_scale(self.trigger_owner_hwnd);
            self.trigger_local_rects_dip
                .iter()
                .map(|&local_dip| local_dip_rect_to_screen_px(owner_rect, local_dip, scale))
                .collect()
        } else {
            self.fallback_trigger_rects_px.clone()
        };

        (popover_rect, trigger_rects)
    }

    /// Resolves all interior popover rects (primary card + any `extra_popover_rects_px`) alongside
    /// active trigger rects.
    pub fn resolve_all_physical_rects(&self) -> (Vec<RectPx>, Vec<RectPx>) {
        let (primary_rect, trigger_rects) = self.resolve_physical_rects();
        let mut rects = Vec::with_capacity(1 + self.extra_popover_rects_px.len());
        rects.push(primary_rect);
        rects.extend_from_slice(&self.extra_popover_rects_px);
        (rects, trigger_rects)
    }
}

pub(super) struct OutsideHookShared {
    pub(super) target: RwLock<PopoverDismissTarget>,
    pub(super) dismissed: AtomicBool,
    pub(super) stopped: AtomicBool,
    pub(super) alt_down: AtomicBool,
    pub(super) paused: Arc<AtomicBool>,
    pub(super) rearm_generation: AtomicUsize,
    pub(super) rearm_left_down: AtomicBool,
    pub(super) rearm_right_down: AtomicBool,
    pub(super) pending_raw_buttons: Mutex<VecDeque<(u16, (i32, i32))>>,
}

impl OutsideHookShared {
    pub(super) fn request_rearm(&self) {
        let left = is_vk_high_bit_down(VK_LBUTTON);
        let right = is_vk_high_bit_down(VK_RBUTTON);
        self.rearm_left_down.store(left, Ordering::Release);
        self.rearm_right_down.store(right, Ordering::Release);
        self.rearm_generation.fetch_add(1, Ordering::AcqRel);
    }
}

/// Options configuring [`super::OutsideClickDismissGuard::start_with_callbacks`].
#[derive(Clone)]
pub struct OutsideClickDismissOptions {
    /// Dismiss when `Escape` is pressed (`true` by default).
    pub dismiss_on_escape: bool,
    /// Start with outside-click trigger checks paused (`false` by default).
    pub initially_paused: bool,
    /// Optional callback notified immediately whenever `VK_MENU` (`Alt`) state changes while
    /// the popover is open so live Option/Alt alternate menu labels refresh instantaneously.
    pub on_alt_changed: Option<Arc<dyn Fn(bool) + Send + Sync>>,
}

impl Default for OutsideClickDismissOptions {
    fn default() -> Self {
        Self {
            dismiss_on_escape: true,
            initially_paused: false,
            on_alt_changed: None,
        }
    }
}
