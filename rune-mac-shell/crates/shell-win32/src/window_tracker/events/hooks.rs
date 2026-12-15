//! Global WinEvent callback state, atomic flags, tray hover preemption, and `win_event_proc`.

use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
#[cfg(test)]
use std::sync::atomic::AtomicI8;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MENUPOPUPSTART,
    EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, GA_ROOT, GUI_INMOVESIZE,
    GUITHREADINFO, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetForegroundWindow,
    GetGUIThreadInfo, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    IsWindow, IsWindowVisible, OBJID_WINDOW, PostMessageW, WS_CAPTION, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT,
};

use super::super::enumerate::{is_shell_desktop_or_taskbar_class, read_window_class};
use super::coalescing::{
    WM_TRACKER_GEOMETRY, WM_TRACKER_WINEVENT, is_focus_or_minimize_win_event,
    should_ignore_win_event_window,
};

/// Maximum queued incremental WinEvents before degrading to a single baseline resync.
const MAX_QUEUED_WIN_EVENTS: usize = 256;
/// Window (ms) within which `>= 2` foreground `LOCATIONCHANGE` events while `VK_LBUTTON` is down
/// activate [`SYNTHETIC_DRAG_ACTIVE`] for custom-drawn titlebars that bypass `MOVESIZESTART`.
pub(in super::super) const SYNTHETIC_DRAG_WINDOW_MS: u64 = 80;

/// Real-time WinEvent preemption callback invoked by `WindowTracker`'s persistent `win_event_proc`
/// when a hovered tray icon's owning process (or a native `#32768` popup menu) emits
/// `EVENT_OBJECT_SHOW` (`0x8002`), `EVENT_OBJECT_LOCATIONCHANGE` (`0x800B`), or
/// `EVENT_SYSTEM_MENUPOPUPSTART` (`0x0006`): `(event, pid, hwnd)`.
/// Callback triggered by `win_event_proc` when a large topmost/borderless overlay window
/// shows, hides, destroys, or cloaks so background screenshot-yield polling wakes immediately.
pub type ScreenshotWakeCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug, Clone, Copy)]
pub(super) struct QueuedWinEvent {
    pub(super) event: u32,
    pub(super) hwnd: isize,
    pub(super) pid: u32,
}

#[derive(Default)]
struct WinEventQueue {
    events: VecDeque<QueuedWinEvent>,
    overflow_needs_resync: bool,
}

/// Real-time WinEvent preemption callback invoked by `WindowTracker`'s persistent `win_event_proc`
/// when a hovered tray icon's owning process (or a native `#32768` popup menu) emits
/// `EVENT_OBJECT_SHOW` (`0x8002`), `EVENT_OBJECT_LOCATIONCHANGE` (`0x800B`), or
/// `EVENT_SYSTEM_MENUPOPUPSTART` (`0x0006`): `(event, pid, hwnd)`.
pub type TrayHoverWinEventCallback = Arc<dyn Fn(u32, u32, isize) + Send + Sync>;
static ACTIVE_TRACKER_HWND: OnceLock<Mutex<isize>> = OnceLock::new();
static TRAY_HOVER_WATCH_PID: AtomicU32 = AtomicU32::new(0);
static TRAY_HOVER_WATCH_OWNER_HWND: AtomicIsize = AtomicIsize::new(0);
static TRAY_HOVER_WATCH_CB: OnceLock<Mutex<Option<TrayHoverWinEventCallback>>> = OnceLock::new();
static SCREENSHOT_WAKE_CB: OnceLock<Mutex<Option<ScreenshotWakeCallback>>> = OnceLock::new();
static WINEVENT_QUEUE: OnceLock<Mutex<WinEventQueue>> = OnceLock::new();
static WINEVENT_WAKE_PENDING: AtomicBool = AtomicBool::new(false);
pub(super) static WINEVENT_GEOMETRY_PENDING: AtomicBool = AtomicBool::new(false);

pub(super) static PENDING_GENIE_RECAPTURE_HWND: AtomicIsize = AtomicIsize::new(0);
static PENDING_GENIE_RECAPTURE_SIZE_CHANGED: AtomicBool = AtomicBool::new(true);
pub(super) static WINDOW_MOVESIZE_ACTIVE: AtomicBool = AtomicBool::new(false);
pub(super) static WINDOW_MOVESIZE_HWND: AtomicIsize = AtomicIsize::new(0);
static SYNTHETIC_DRAG_ACTIVE: AtomicBool = AtomicBool::new(false);
static SYNTHETIC_DRAG_HWND: AtomicIsize = AtomicIsize::new(0);
pub(super) static CACHED_FG_ROOT_HWND: AtomicIsize = AtomicIsize::new(0);
static DRAG_START_HWND: AtomicIsize = AtomicIsize::new(0);
static DRAG_START_W: AtomicI32 = AtomicI32::new(-1);
static DRAG_START_H: AtomicI32 = AtomicI32::new(-1);
static SYNTHETIC_STREAK_HWND: AtomicIsize = AtomicIsize::new(0);
static SYNTHETIC_STREAK_FIRST_MS: AtomicU64 = AtomicU64::new(0);
static SYNTHETIC_STREAK_COUNT: AtomicU32 = AtomicU32::new(0);
static SYNTHETIC_STREAK_RECT: [AtomicI32; 4] = [
    AtomicI32::new(0),
    AtomicI32::new(0),
    AtomicI32::new(-1),
    AtomicI32::new(-1),
];
#[cfg(test)]
static TEST_ALLOW_OWN_PID_FOR_WINEVENT: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static TEST_LBUTTON_DOWN_OVERRIDE: AtomicI8 = AtomicI8::new(-1);
static CACHED_CURRENT_PID: AtomicU32 = AtomicU32::new(0);
static FOREGROUND_LOCATION_DIRTY: AtomicBool = AtomicBool::new(false);
static EXTERNAL_FOREGROUND_ZORDER_DIRTY: AtomicBool = AtomicBool::new(false);
static SCREENSHOT_OVERLAY_DIRTY: AtomicBool = AtomicBool::new(false);
static SCREENSHOT_OVERLAY_ACTIVE: AtomicBool = AtomicBool::new(false);

fn winevent_queue_slot() -> &'static Mutex<WinEventQueue> {
    WINEVENT_QUEUE.get_or_init(|| Mutex::new(WinEventQueue::default()))
}

fn enqueue_incremental_win_event(event: u32, hwnd: isize, pid: u32) {
    {
        let mut q = winevent_queue_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if q.events.len() >= MAX_QUEUED_WIN_EVENTS {
            q.events.clear();
            q.overflow_needs_resync = true;
        } else {
            q.events.push_back(QueuedWinEvent { event, hwnd, pid });
        }
    }
    if WINEVENT_WAKE_PENDING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let target_raw = *tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
        if target_raw != 0 {
            let posted = unsafe {
                PostMessageW(
                    Some(HWND(target_raw as *mut c_void)),
                    WM_TRACKER_WINEVENT,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
            if posted.is_err() {
                WINEVENT_WAKE_PENDING.store(false, Ordering::Release);
            }
        } else {
            WINEVENT_WAKE_PENDING.store(false, Ordering::Release);
        }
    }
}

pub(super) fn drain_incremental_win_events() -> (Vec<QueuedWinEvent>, bool) {
    WINEVENT_WAKE_PENDING.store(false, Ordering::Release);
    let mut q = winevent_queue_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let overflow = std::mem::replace(&mut q.overflow_needs_resync, false);
    let events = q.events.drain(..).collect();
    (events, overflow)
}

pub(in super::super) fn tracker_hwnd_slot() -> &'static Mutex<isize> {
    ACTIVE_TRACKER_HWND.get_or_init(|| Mutex::new(0))
}

#[inline]
fn tray_hover_watch_cb_slot() -> &'static Mutex<Option<TrayHoverWinEventCallback>> {
    TRAY_HOVER_WATCH_CB.get_or_init(|| Mutex::new(None))
}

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

pub(super) fn reset_tracker_global_flags() {
    {
        let mut q = winevent_queue_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        q.events.clear();
        q.overflow_needs_resync = false;
    }
    WINEVENT_WAKE_PENDING.store(false, Ordering::Release);
    WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
    PENDING_GENIE_RECAPTURE_HWND.store(0, Ordering::Release);
    PENDING_GENIE_RECAPTURE_SIZE_CHANGED.store(true, Ordering::Release);
    WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
    WINDOW_MOVESIZE_HWND.store(0, Ordering::Release);
    SYNTHETIC_DRAG_ACTIVE.store(false, Ordering::Release);
    SYNTHETIC_DRAG_HWND.store(0, Ordering::Release);
    CACHED_FG_ROOT_HWND.store(0, Ordering::Release);
    clear_drag_start_size();
    clear_synthetic_streak();
    FOREGROUND_LOCATION_DIRTY.store(false, Ordering::Release);
    EXTERNAL_FOREGROUND_ZORDER_DIRTY.store(false, Ordering::Release);
    SCREENSHOT_OVERLAY_DIRTY.store(false, Ordering::Release);
    SCREENSHOT_OVERLAY_ACTIVE.store(false, Ordering::Release);
}

#[inline]
fn monotonic_ms() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

#[inline]
fn is_physical_lbutton_down() -> bool {
    #[cfg(test)]
    {
        match TEST_LBUTTON_DOWN_OVERRIDE.load(Ordering::Acquire) {
            0 => return false,
            1 => return true,
            _ => {}
        }
    }
    unsafe { ((GetAsyncKeyState(i32::from(VK_LBUTTON.0)) as u16) & 0x8000) != 0 }
}

fn query_window_rect_tuple(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    let mut rc = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rc) }
        .is_ok()
        .then_some((rc.left, rc.top, rc.right, rc.bottom))
}

fn query_window_wh(hwnd: HWND) -> Option<(i32, i32)> {
    query_window_rect_tuple(hwnd).map(|(l, t, r, b)| ((r - l).max(0), (b - t).max(0)))
}

fn store_drag_start_size(raw: isize, w: i32, h: i32) {
    DRAG_START_W.store(w, Ordering::Release);
    DRAG_START_H.store(h, Ordering::Release);
    DRAG_START_HWND.store(raw, Ordering::Release);
}

fn clear_drag_start_size() {
    DRAG_START_HWND.store(0, Ordering::Release);
    DRAG_START_W.store(-1, Ordering::Release);
    DRAG_START_H.store(-1, Ordering::Release);
}

fn store_synthetic_streak_rect(rect: Option<(i32, i32, i32, i32)>) {
    let vals = rect.unwrap_or((0, 0, -1, -1));
    SYNTHETIC_STREAK_RECT[0].store(vals.0, Ordering::Release);
    SYNTHETIC_STREAK_RECT[1].store(vals.1, Ordering::Release);
    SYNTHETIC_STREAK_RECT[2].store(vals.2, Ordering::Release);
    SYNTHETIC_STREAK_RECT[3].store(vals.3, Ordering::Release);
}

fn load_synthetic_streak_rect() -> Option<(i32, i32, i32, i32)> {
    let (l, t, r, b) = (
        SYNTHETIC_STREAK_RECT[0].load(Ordering::Acquire),
        SYNTHETIC_STREAK_RECT[1].load(Ordering::Acquire),
        SYNTHETIC_STREAK_RECT[2].load(Ordering::Acquire),
        SYNTHETIC_STREAK_RECT[3].load(Ordering::Acquire),
    );
    (r >= l && b >= t).then_some((l, t, r, b))
}

fn clear_synthetic_streak() {
    SYNTHETIC_STREAK_COUNT.store(0, Ordering::Release);
    SYNTHETIC_STREAK_HWND.store(0, Ordering::Release);
    SYNTHETIC_STREAK_FIRST_MS.store(0, Ordering::Release);
    store_synthetic_streak_rect(None);
}

fn record_drag_start_from_hwnd(raw: isize, hwnd: HWND) {
    if let Some((w, h)) = query_window_wh(hwnd) {
        store_drag_start_size(raw, w, h);
    } else {
        store_drag_start_size(raw, -1, -1);
    }
}

pub(in super::super) fn take_drag_start_size_changed(raw: isize, cur_w: i32, cur_h: i32) -> Option<bool> {
    if raw == 0 {
        return None;
    }
    let start_hwnd = DRAG_START_HWND.swap(0, Ordering::AcqRel);
    let start_w = DRAG_START_W.swap(-1, Ordering::AcqRel);
    let start_h = DRAG_START_H.swap(-1, Ordering::AcqRel);
    if start_hwnd == raw && start_w >= 0 && start_h >= 0 {
        Some(cur_w != start_w || cur_h != start_h)
    } else {
        None
    }
}

pub(super) fn set_pending_moved_with_size_flag(raw: isize, size_changed: bool) {
    PENDING_GENIE_RECAPTURE_SIZE_CHANGED.store(size_changed, Ordering::Release);
    PENDING_GENIE_RECAPTURE_HWND.store(raw, Ordering::Release);
}

#[cfg(test)]
pub(in super::super) fn set_synthetic_drag_test_overrides(
    allow_own_pid: bool,
    lbutton_down: Option<bool>,
) {
    TEST_ALLOW_OWN_PID_FOR_WINEVENT.store(allow_own_pid, Ordering::Release);
    let flag = match lbutton_down {
        Some(true) => 1,
        Some(false) => 0,
        None => -1,
    };
    TEST_LBUTTON_DOWN_OVERRIDE.store(flag, Ordering::Release);
}

#[cfg(test)]
pub(in super::super) fn is_synthetic_drag_active_for_test() -> bool {
    SYNTHETIC_DRAG_ACTIVE.load(Ordering::Acquire)
}

#[cfg(test)]
pub(in super::super) fn reset_hooks_state_for_test() {
    set_synthetic_drag_test_overrides(false, None);
    TRAY_HOVER_WATCH_PID.store(0, Ordering::Release);
    TRAY_HOVER_WATCH_OWNER_HWND.store(0, Ordering::Release);
    crate::tray::reset_tray_menu_align_for_test();
    reset_tracker_global_flags();
}

/// Arms or clears the real-time tray hover WinEvent preemption fast path inside `win_event_proc`.
///
/// Passing `owner_pid == 0` or `cb.is_none()` disarms the watch so `win_event_proc` short-circuits
/// with a single relaxed/acquire atomic load (zero overhead while not hovering a tray icon).
pub fn set_tray_hover_winevent_watch(
    owner_pid: u32,
    owner_hwnd: isize,
    cb: Option<TrayHoverWinEventCallback>,
) {
    if owner_pid == 0 || cb.is_none() {
        TRAY_HOVER_WATCH_PID.store(0, Ordering::Release);
        TRAY_HOVER_WATCH_OWNER_HWND.store(0, Ordering::Release);
        let mut slot = tray_hover_watch_cb_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *slot = None;
        return;
    }
    {
        let mut slot = tray_hover_watch_cb_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *slot = cb;
    }
    TRAY_HOVER_WATCH_OWNER_HWND.store(owner_hwnd, Ordering::Release);
    TRAY_HOVER_WATCH_PID.store(owner_pid, Ordering::Release);
}

/// Pure predicate deciding whether a root-window WinEvent should wake the tray hover preemption
/// callback.
#[inline]
pub const fn should_dispatch_tray_hover_winevent(
    event: u32,
    watched_pid: u32,
    watched_owner_hwnd: isize,
    pid: u32,
    win_owner_hwnd: isize,
    is_menu_class: bool,
) -> bool {
    if watched_pid == 0 {
        return false;
    }
    match event {
        EVENT_OBJECT_LOCATIONCHANGE => pid == watched_pid,
        EVENT_SYSTEM_MENUPOPUPSTART => true,
        EVENT_OBJECT_SHOW => {
            pid == watched_pid
                || (watched_owner_hwnd != 0 && win_owner_hwnd == watched_owner_hwnd)
                || is_menu_class
        }
        _ => false,
    }
}

fn maybe_dispatch_tray_hover_win_event(event: u32, pid: u32, hwnd: HWND, raw: isize) {
    let watched_pid = TRAY_HOVER_WATCH_PID.load(Ordering::Acquire);
    if watched_pid == 0 {
        return;
    }
    let should_fire = match event {
        EVENT_OBJECT_LOCATIONCHANGE => {
            should_dispatch_tray_hover_winevent(event, watched_pid, 0, pid, 0, false)
        }
        EVENT_SYSTEM_MENUPOPUPSTART => true,
        EVENT_OBJECT_SHOW => {
            if pid == watched_pid {
                true
            } else {
                let watched_owner = TRAY_HOVER_WATCH_OWNER_HWND.load(Ordering::Acquire);
                let win_owner = if watched_owner != 0 {
                    unsafe { GetWindow(hwnd, GW_OWNER) }
                        .map(|h| h.0 as isize)
                        .unwrap_or(0)
                } else {
                    0
                };
                let is_menu = if watched_owner != 0 && win_owner == watched_owner {
                    false
                } else {
                    read_window_class(hwnd) == "#32768"
                };
                should_dispatch_tray_hover_winevent(
                    event,
                    watched_pid,
                    watched_owner,
                    pid,
                    win_owner,
                    is_menu,
                )
            }
        }
        _ => false,
    };
    if !should_fire {
        return;
    }
    // Clone the `Arc` under a minimal lock and release immediately before invoking the callback.
    let cb_opt = {
        let slot = tray_hover_watch_cb_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slot.clone()
    };
    if let Some(cb) = cb_opt {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cb(event, pid, raw)));
    }
}

#[inline]
pub(crate) fn current_process_id_cached() -> u32 {
    let cached = CACHED_CURRENT_PID.load(Ordering::Relaxed);
    if cached != 0 {
        return cached;
    }
    let pid = unsafe { GetCurrentProcessId() };
    CACHED_CURRENT_PID.store(pid, Ordering::Relaxed);
    pid
}

/// Returns `true` when the active foreground window posted an `EVENT_OBJECT_LOCATIONCHANGE`
/// (e.g. `F11` fullscreen toggle) that has not yet been sampled by the main loop's `>= 120 ms`
/// coalesced single-window reader.
#[inline]
pub fn is_foreground_location_dirty() -> bool {
    FOREGROUND_LOCATION_DIRTY.load(Ordering::Acquire)
}

/// Atomically consumes and clears the foreground window location dirty flag.
#[inline]
pub fn take_foreground_location_dirty() -> bool {
    FOREGROUND_LOCATION_DIRTY.swap(false, Ordering::AcqRel)
}

/// Returns and clears whether an external root window triggered `EVENT_SYSTEM_FOREGROUND`,
/// requiring a single lightweight `SWP_NOACTIVATE` Z-order keep-alive on non-fullscreen MenuBars.
#[inline]
pub fn take_external_foreground_zorder_dirty() -> bool {
    EXTERNAL_FOREGROUND_ZORDER_DIRTY.swap(false, Ordering::AcqRel)
}

/// Invokes the live `win_event_proc` callback directly for deterministic unit-test verification
/// of line-1 `OBJID_CURSOR` / `OBJID_CARET` / child-control / invalid-`HWND` short-circuiting.
pub fn dispatch_win_event_for_test(event: u32, hwnd: isize, id_object: i32, id_child: i32) {
    unsafe {
        win_event_proc(
            HWINEVENTHOOK::default(),
            event,
            HWND(hwnd as *mut c_void),
            id_object,
            id_child,
            0,
            0,
        );
    }
}

/// Returns `true` when either native `EVENT_SYSTEM_MOVESIZE` or custom-titlebar synthetic
/// drag freeze is currently active (`< 2 ns` atomic check, 0 Win32 syscalls).
#[inline]
pub fn is_effective_drag_active() -> bool {
    WINDOW_MOVESIZE_ACTIVE.load(Ordering::Acquire) || SYNTHETIC_DRAG_ACTIVE.load(Ordering::Acquire)
}

#[inline]
fn thread_in_native_movesize() -> bool {
    let mut gti = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetGUIThreadInfo(0, &mut gti) }.is_ok() && (gti.flags.0 & GUI_INMOVESIZE.0) != 0
}

#[inline]
fn is_window_alive_hwnd(raw: isize) -> bool {
    raw != 0 && unsafe { IsWindow(Some(HWND(raw as *mut c_void))) }.as_bool()
}

fn dispatch_healed_drag_exit_refresh(raw: isize) {
    if raw == 0 {
        return;
    }
    WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
    FOREGROUND_LOCATION_DIRTY.store(true, Ordering::Release);
    let tracker_raw = *tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
    if tracker_raw != 0 {
        post_geometry_event(EVENT_SYSTEM_MOVESIZEEND, HWND(raw as *mut c_void));
    } else if let Some((cur_w, cur_h)) = query_window_wh(HWND(raw as *mut c_void)) {
        let size_changed = take_drag_start_size_changed(raw, cur_w, cur_h).unwrap_or(false);
        set_pending_moved_with_size_flag(raw, size_changed);
    }
}

/// Dual-mode drag self-healing probe invoked each poller tick.
///
/// - When `!mouse_left_down`, immediately clears `SYNTHETIC_DRAG_ACTIVE` and verifies stuck
///   native `WINDOW_MOVESIZE_ACTIVE` against `GetGUIThreadInfo(0)` (`GUI_INMOVESIZE`), triggering a
///   single coalesced exit refresh (`<= 60 ms`) when an orphaned drag heals.
/// - Also clears either flag if its tracked `HWND` is no longer live (`!IsWindow`).
pub fn poll_and_heal_drag_state(mouse_left_down: bool) -> bool {
    let mut exited_hwnd = 0isize;

    if WINDOW_MOVESIZE_ACTIVE.load(Ordering::Acquire) {
        let raw = WINDOW_MOVESIZE_HWND.load(Ordering::Acquire);
        let dead = !is_window_alive_hwnd(raw);
        let stuck = !mouse_left_down && !thread_in_native_movesize();
        if dead || stuck {
            WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
            WINDOW_MOVESIZE_HWND.store(0, Ordering::Release);
            if raw != 0 {
                exited_hwnd = raw;
            }
        }
    }

    if SYNTHETIC_DRAG_ACTIVE.load(Ordering::Acquire) {
        let raw = SYNTHETIC_DRAG_HWND.load(Ordering::Acquire);
        let dead = !is_window_alive_hwnd(raw);
        if !mouse_left_down || dead {
            SYNTHETIC_DRAG_ACTIVE.store(false, Ordering::Release);
            SYNTHETIC_DRAG_HWND.store(0, Ordering::Release);
            clear_synthetic_streak();
            if raw != 0 {
                exited_hwnd = raw;
            }
        }
    }

    if exited_hwnd != 0 {
        dispatch_healed_drag_exit_refresh(exited_hwnd);
    }

    is_effective_drag_active()
}

/// Returns `true` while an external top-level window is in an active `EVENT_SYSTEM_MOVESIZE`
/// drag/resize modal loop or synthetic titlebar drag (auto-self-heals dead HWNDs).
pub fn is_window_movesize_active() -> bool {
    if WINDOW_MOVESIZE_ACTIVE.load(Ordering::Acquire) {
        let raw = WINDOW_MOVESIZE_HWND.load(Ordering::Acquire);
        if is_window_alive_hwnd(raw) {
            return true;
        }
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        WINDOW_MOVESIZE_HWND.store(0, Ordering::Release);
    }
    if SYNTHETIC_DRAG_ACTIVE.load(Ordering::Acquire) {
        let raw = SYNTHETIC_DRAG_HWND.load(Ordering::Acquire);
        if is_window_alive_hwnd(raw) {
            return true;
        }
        SYNTHETIC_DRAG_ACTIVE.store(false, Ordering::Release);
        SYNTHETIC_DRAG_HWND.store(0, Ordering::Release);
        clear_synthetic_streak();
    }
    false
}

pub(super) fn tracked_window_hwnds() -> &'static RwLock<HashSet<isize>> {
    static SET: OnceLock<RwLock<HashSet<isize>>> = OnceLock::new();
    SET.get_or_init(|| RwLock::new(HashSet::new()))
}

#[inline]
fn is_tracked_window_hwnd(raw: isize) -> bool {
    raw != 0
        && tracked_window_hwnds()
            .read()
            .map(|g| g.contains(&raw))
            .unwrap_or(false)
}

/// Atomically consumes the latest pending moved/resized window and whether its `(w, h)` changed
/// compared to drag start (`(hwnd, size_changed)`), returning `None` when none is pending.
pub fn take_pending_moved_with_size_flag() -> Option<(isize, bool)> {
    let hwnd = PENDING_GENIE_RECAPTURE_HWND.swap(0, Ordering::AcqRel);
    if hwnd == 0 {
        return None;
    }
    let size_changed = PENDING_GENIE_RECAPTURE_SIZE_CHANGED.swap(true, Ordering::AcqRel);
    Some((hwnd, size_changed))
}

/// Takes the most recent top-level `HWND` whose size changed (e.g. maximize/restore/snap) or that
/// completed a user move/resize (`EVENT_SYSTEM_MOVESIZEEND`), returning `0` when none is pending.
pub fn take_pending_genie_recapture_hwnd() -> isize {
    take_pending_moved_with_size_flag().map_or(0, |(hwnd, _)| hwnd)
}

fn post_geometry_event(event: u32, hwnd: HWND) {
    if WINEVENT_GEOMETRY_PENDING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let target_raw = *tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
    if target_raw != 0 {
        let posted = unsafe {
            PostMessageW(
                Some(HWND(target_raw as *mut c_void)),
                WM_TRACKER_GEOMETRY,
                WPARAM(event as usize),
                LPARAM(hwnd.0 as isize),
            )
        };
        if posted.is_err() {
            WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
        }
    } else {
        WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
        let raw = hwnd.0 as isize;
        if event == EVENT_SYSTEM_MOVESIZEEND && raw != 0 {
            let size_changed = query_window_wh(hwnd)
                .and_then(|(w, h)| take_drag_start_size_changed(raw, w, h))
                .unwrap_or(false);
            set_pending_moved_with_size_flag(raw, size_changed);
        }
    }
}

pub(super) unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.is_invalid() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        unsafe { win_event_proc_inner(event, hwnd) };
    }));
}

pub(in super::super) fn try_advance_synthetic_drag_streak_at(
    raw: isize,
    hwnd: HWND,
    lbutton_down: bool,
    now_ms: u64,
) -> bool {
    if !lbutton_down || raw == 0 {
        clear_synthetic_streak();
        return false;
    }
    let cur_rect = query_window_rect_tuple(hwnd);
    let prev_hwnd = SYNTHETIC_STREAK_HWND.load(Ordering::Acquire);
    let prev_ms = SYNTHETIC_STREAK_FIRST_MS.load(Ordering::Acquire);
    let prev_cnt = SYNTHETIC_STREAK_COUNT.load(Ordering::Acquire);
    if prev_hwnd == raw
        && prev_cnt >= 1
        && now_ms.saturating_sub(prev_ms) <= SYNTHETIC_DRAG_WINDOW_MS
        && let (Some(prev_rect), Some(cur)) = (load_synthetic_streak_rect(), cur_rect)
    {
        if cur == prev_rect {
            SYNTHETIC_STREAK_FIRST_MS.store(now_ms, Ordering::Release);
            return false;
        }
        SYNTHETIC_STREAK_COUNT.store(prev_cnt.saturating_add(1), Ordering::Release);
        store_synthetic_streak_rect(Some(cur));
        store_drag_start_size(
            raw,
            (prev_rect.2 - prev_rect.0).max(0),
            (prev_rect.3 - prev_rect.1).max(0),
        );
        WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
        FOREGROUND_LOCATION_DIRTY.store(false, Ordering::Release);
        SYNTHETIC_DRAG_HWND.store(raw, Ordering::Release);
        SYNTHETIC_DRAG_ACTIVE.store(true, Ordering::Release);
        return true;
    }
    store_synthetic_streak_rect(cur_rect);
    SYNTHETIC_STREAK_FIRST_MS.store(now_ms, Ordering::Release);
    SYNTHETIC_STREAK_HWND.store(raw, Ordering::Release);
    SYNTHETIC_STREAK_COUNT.store(1, Ordering::Release);
    false
}

fn handle_location_change_idle_or_synthetic(raw: isize, hwnd: HWND) {
    let mut cached_fg = CACHED_FG_ROOT_HWND.load(Ordering::Acquire);
    if cached_fg == 0 {
        cached_fg = unsafe { GetForegroundWindow() }.0 as isize;
        if cached_fg != 0 {
            CACHED_FG_ROOT_HWND.store(cached_fg, Ordering::Release);
        }
    }
    if raw == 0 || raw != cached_fg {
        return;
    }
    if is_physical_lbutton_down() {
        let _ = try_advance_synthetic_drag_streak_at(raw, hwnd, true, monotonic_ms());
        return;
    }
    if SYNTHETIC_STREAK_COUNT.load(Ordering::Acquire) != 0 {
        clear_synthetic_streak();
    }
    FOREGROUND_LOCATION_DIRTY.store(true, Ordering::Release);
    post_geometry_event(EVENT_OBJECT_LOCATIONCHANGE, hwnd);
}

fn maybe_flag_screenshot_overlay_candidate(event: u32, hwnd: HWND) {
    if !matches!(
        event,
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_FOREGROUND
    ) {
        return;
    }
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TRANSPARENT.0) == 0
        && ((ex_style & WS_EX_TOPMOST.0) != 0 || (style & WS_CAPTION.0) == 0)
    {
        let mut rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok()
            && (rc.right - rc.left) >= 640
            && (rc.bottom - rc.top) >= 400
        {
            mark_screenshot_overlay_dirty_and_wake();
        }
    }
}

fn should_enqueue_remaining_win_event(event: u32, hwnd: HWND, raw: isize) -> bool {
    match event {
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED => {
            if event == EVENT_OBJECT_CREATE && !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return false;
            }
            if event == EVENT_OBJECT_CLOAKED {
                return is_tracked_window_hwnd(raw);
            }
            let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
                .map(|h| !h.0.is_null())
                .unwrap_or(false);
            if should_ignore_win_event_window(true, false, ex_style, has_owner, false) {
                return false;
            }
            let class_name = read_window_class(hwnd);
            !is_shell_desktop_or_taskbar_class(&class_name)
        }
        EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY => is_tracked_window_hwnd(raw),
        EVENT_OBJECT_NAMECHANGE if !is_tracked_window_hwnd(raw) => {
            let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
            let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
                .map(|h| !h.0.is_null())
                .unwrap_or(false);
            !should_ignore_win_event_window(is_visible, false, ex_style, has_owner, false)
                && unsafe { GetForegroundWindow() } == hwnd
        }
        _ => true,
    }
}

unsafe fn win_event_proc_inner(event: u32, hwnd: HWND) {
    let raw = hwnd.0 as isize;
    if event == EVENT_OBJECT_LOCATIONCHANGE
        && is_effective_drag_active()
        && TRAY_HOVER_WATCH_PID.load(Ordering::Acquire) == 0
        && !crate::tray::is_tray_menu_align_active()
    {
        return;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    #[cfg(test)]
    let skip_own = !TEST_ALLOW_OWN_PID_FOR_WINEVENT.load(Ordering::Acquire);
    #[cfg(not(test))]
    let skip_own = true;
    if skip_own && pid == current_process_id_cached() {
        return;
    }
    if SCREENSHOT_OVERLAY_ACTIVE.load(Ordering::Acquire)
        && matches!(
            event,
            EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY | EVENT_OBJECT_CLOAKED
        )
    {
        mark_screenshot_overlay_dirty_and_wake();
    }
    let tracked_teardown =
        (event == EVENT_OBJECT_DESTROY || event == EVENT_OBJECT_HIDE) && is_tracked_window_hwnd(raw);
    if !tracked_teardown && (pid == 0 || unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd) {
        return;
    }
    maybe_flag_screenshot_overlay_candidate(event, hwnd);
    maybe_dispatch_tray_hover_win_event(event, pid, hwnd, raw);
    if matches!(
        event,
        EVENT_SYSTEM_MENUPOPUPSTART | EVENT_OBJECT_SHOW | EVENT_OBJECT_LOCATIONCHANGE
    ) {
        crate::tray::on_tray_menu_align_win_event(event, pid, hwnd);
    }
    if event == EVENT_SYSTEM_MENUPOPUPSTART {
        return;
    }
    if event == EVENT_SYSTEM_MOVESIZESTART {
        clear_synthetic_streak();
        SYNTHETIC_DRAG_ACTIVE.store(false, Ordering::Release);
        SYNTHETIC_DRAG_HWND.store(0, Ordering::Release);
        WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
        record_drag_start_from_hwnd(raw, hwnd);
        WINDOW_MOVESIZE_HWND.store(raw, Ordering::Release);
        WINDOW_MOVESIZE_ACTIVE.store(true, Ordering::Release);
        return;
    }
    if event == EVENT_SYSTEM_MOVESIZEEND
        || ((event == EVENT_OBJECT_DESTROY || event == EVENT_OBJECT_HIDE)
            && (raw == WINDOW_MOVESIZE_HWND.load(Ordering::Acquire)
                || raw == SYNTHETIC_DRAG_HWND.load(Ordering::Acquire)))
    {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        WINDOW_MOVESIZE_HWND.store(0, Ordering::Release);
        SYNTHETIC_DRAG_ACTIVE.store(false, Ordering::Release);
        SYNTHETIC_DRAG_HWND.store(0, Ordering::Release);
        clear_synthetic_streak();
    }
    if (event == EVENT_OBJECT_DESTROY || event == EVENT_OBJECT_HIDE)
        && raw == CACHED_FG_ROOT_HWND.load(Ordering::Acquire)
    {
        CACHED_FG_ROOT_HWND.store(0, Ordering::Release);
    }
    if event == EVENT_OBJECT_LOCATIONCHANGE {
        if !is_effective_drag_active() {
            handle_location_change_idle_or_synthetic(raw, hwnd);
        }
        return;
    }
    if event == EVENT_SYSTEM_FOREGROUND {
        let prev_drag_hwnd = SYNTHETIC_DRAG_HWND.load(Ordering::Acquire);
        if prev_drag_hwnd != raw {
            SYNTHETIC_DRAG_ACTIVE.store(false, Ordering::Release);
            SYNTHETIC_DRAG_HWND.store(0, Ordering::Release);
            clear_synthetic_streak();
            if prev_drag_hwnd != 0 && DRAG_START_HWND.load(Ordering::Acquire) == prev_drag_hwnd {
                clear_drag_start_size();
            }
        }
        CACHED_FG_ROOT_HWND.store(raw, Ordering::Release);
        EXTERNAL_FOREGROUND_ZORDER_DIRTY.store(true, Ordering::Release);
    }
    if is_focus_or_minimize_win_event(event) {
        enqueue_incremental_win_event(event, raw, pid);
        return;
    }
    if event == EVENT_SYSTEM_MOVESIZEEND {
        post_geometry_event(event, hwnd);
        return;
    }
    if !should_enqueue_remaining_win_event(event, hwnd, raw) {
        return;
    }
    enqueue_incremental_win_event(event, raw, pid);
}
