//! Screenshot & screen-recording overlay WinEvent wakeup hints and teardown filters.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, GWL_EXSTYLE, GWL_STYLE,
    GetWindowLongPtrW, GetWindowRect, WS_CAPTION, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

use super::super::enumerate::{is_shell_desktop_or_taskbar_class, read_window_class};

const CAPTURE_OVERLAY_MIN_WIDTH_PX: i32 = 640;
const CAPTURE_OVERLAY_MIN_HEIGHT_PX: i32 = 400;

/// Callback triggered by `win_event_proc` when a large topmost/borderless overlay window
/// shows, hides, destroys, or cloaks so background screenshot-yield polling wakes immediately.
pub type ScreenshotWakeCallback = Arc<dyn Fn() + Send + Sync>;

static SCREENSHOT_WAKE_CB: OnceLock<Mutex<Option<ScreenshotWakeCallback>>> = OnceLock::new();
static SCREENSHOT_OVERLAY_DIRTY: AtomicBool = AtomicBool::new(false);
static SCREENSHOT_OVERLAY_ACTIVE: AtomicBool = AtomicBool::new(false);
static ACTIVE_SCREENSHOT_OVERLAY_HWND: AtomicIsize = AtomicIsize::new(0);

#[inline]
fn screenshot_wake_cb_slot() -> &'static Mutex<Option<ScreenshotWakeCallback>> {
    SCREENSHOT_WAKE_CB.get_or_init(|| Mutex::new(None))
}

/// Registers an optional wakeup callback triggered when a potential fullscreen screenshot overlay
/// shows, hides, destroys, or cloaks in `win_event_proc`.
pub fn set_screenshot_overlay_wake_callback(cb: Option<ScreenshotWakeCallback>) {
    let mut slot = screenshot_wake_cb_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *slot = cb;
}

/// Returns and clears whether `win_event_proc` saw a fullscreen screenshot overlay enter/exit.
#[inline]
pub fn take_screenshot_overlay_dirty() -> bool {
    SCREENSHOT_OVERLAY_DIRTY.swap(false, Ordering::AcqRel)
}

/// Returns `true` when `win_event_proc` has flagged a pending screenshot overlay re-probe.
#[inline]
pub fn is_screenshot_overlay_dirty() -> bool {
    SCREENSHOT_OVERLAY_DIRTY.load(Ordering::Acquire)
}

/// Updates whether the shell currently has an active fullscreen screenshot overlay yield in effect
/// so `EVENT_OBJECT_HIDE`/`DESTROY`/`CLOAKED` events wake the poller immediately on exit.
#[inline]
pub fn set_screenshot_overlay_active_hint(active: bool) {
    SCREENSHOT_OVERLAY_ACTIVE.store(active, Ordering::Release);
    if !active {
        ACTIVE_SCREENSHOT_OVERLAY_HWND.store(0, Ordering::Release);
    }
}

/// Returns `true` while Screenshot / Screen-Recording Yield Mode is active.
#[inline]
pub fn is_screenshot_overlay_active_hint() -> bool {
    SCREENSHOT_OVERLAY_ACTIVE.load(Ordering::Acquire)
}

/// Returns the active screenshot/recorder overlay `HWND` tracked by Screenshot Yield Mode (`0` if none).
#[inline]
pub fn active_screenshot_overlay_hwnd_hint() -> isize {
    ACTIVE_SCREENSHOT_OVERLAY_HWND.load(Ordering::Acquire)
}

/// Updates the active screenshot/recorder overlay `HWND` (`0` clears the tracked handle).
#[inline]
pub fn set_active_screenshot_overlay_hwnd_hint(hwnd: isize) {
    ACTIVE_SCREENSHOT_OVERLAY_HWND.store(hwnd, Ordering::Release);
}

#[inline]
pub(super) fn reset_screenshot_overlay_hints() {
    SCREENSHOT_OVERLAY_DIRTY.store(false, Ordering::Release);
    SCREENSHOT_OVERLAY_ACTIVE.store(false, Ordering::Release);
    ACTIVE_SCREENSHOT_OVERLAY_HWND.store(0, Ordering::Release);
}

fn mark_screenshot_overlay_dirty_and_wake() {
    SCREENSHOT_OVERLAY_DIRTY.store(true, Ordering::Release);
    let cb_opt = screenshot_wake_cb_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(cb) = cb_opt {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cb()));
    }
}

/// Pure filter deciding whether `HIDE` / `DESTROY` / `CLOAKED` should wake screenshot-overlay
/// re-probing: rejects child-control teardown noise unless the event targets the active overlay.
#[inline]
pub(in super::super) const fn should_wake_screenshot_overlay_on_teardown_event(
    overlay_active: bool,
    event: u32,
    raw_hwnd: isize,
    active_overlay_hwnd: isize,
    is_root_window: bool,
) -> bool {
    if !overlay_active
        || !matches!(
            event,
            EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY | EVENT_OBJECT_CLOAKED
        )
    {
        return false;
    }
    (active_overlay_hwnd != 0 && raw_hwnd == active_overlay_hwnd) || is_root_window
}

#[inline]
fn query_window_wh_opt(hwnd: HWND) -> Option<(i32, i32)> {
    let mut rc = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rc) }
        .is_ok()
        .then_some((rc.right - rc.left, rc.bottom - rc.top))
}

#[inline]
pub(super) fn notify_teardown_if_relevant(
    event: u32,
    hwnd: HWND,
    raw: isize,
    is_root_window: bool,
) {
    let active_ss_hwnd = ACTIVE_SCREENSHOT_OVERLAY_HWND.load(Ordering::Acquire);
    if !should_wake_screenshot_overlay_on_teardown_event(
        SCREENSHOT_OVERLAY_ACTIVE.load(Ordering::Acquire),
        event,
        raw,
        active_ss_hwnd,
        is_root_window,
    ) {
        return;
    }
    let should_wake = active_ss_hwnd == 0
        || raw == active_ss_hwnd
        || query_window_wh_opt(hwnd)
            .is_none_or(|(w, h)| w >= CAPTURE_OVERLAY_MIN_WIDTH_PX && h >= CAPTURE_OVERLAY_MIN_HEIGHT_PX);
    if should_wake {
        mark_screenshot_overlay_dirty_and_wake();
    }
}

pub(super) fn maybe_flag_screenshot_overlay_candidate(
    event: u32,
    hwnd: HWND,
    effective_drag_active: bool,
) {
    if effective_drag_active
        || !matches!(
            event,
            EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_FOREGROUND
        )
    {
        return;
    }
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TRANSPARENT.0) == 0
        && ((ex_style & WS_EX_TOPMOST.0) != 0 || (style & WS_CAPTION.0) == 0)
        && query_window_wh_opt(hwnd)
            .is_some_and(|(w, h)| w >= CAPTURE_OVERLAY_MIN_WIDTH_PX && h >= CAPTURE_OVERLAY_MIN_HEIGHT_PX)
        && !is_shell_desktop_or_taskbar_class(&read_window_class(hwnd))
    {
        mark_screenshot_overlay_dirty_and_wake();
    }
}
