//! Global WinEvent callback state, atomic flags, tray hover preemption, and `win_event_proc`.

use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MENUPOPUPSTART,
    EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, GA_ROOT, GW_OWNER, GWL_EXSTYLE,
    GWL_STYLE, GetAncestor, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, OBJID_WINDOW, PostMessageW, WS_CAPTION,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

use super::super::enumerate::{is_shell_desktop_or_taskbar_class, read_window_class};
use super::coalescing::{
    WM_TRACKER_GEOMETRY, WM_TRACKER_WINEVENT, is_focus_or_minimize_win_event,
    should_ignore_win_event_window,
};

/// Maximum queued incremental WinEvents before degrading to a single baseline resync.
const MAX_QUEUED_WIN_EVENTS: usize = 256;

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
pub(super) static WINDOW_MOVESIZE_ACTIVE: AtomicBool = AtomicBool::new(false);
pub(super) static WINDOW_MOVESIZE_HWND: AtomicIsize = AtomicIsize::new(0);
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
    FOREGROUND_LOCATION_DIRTY.store(false, Ordering::Release);
    EXTERNAL_FOREGROUND_ZORDER_DIRTY.store(false, Ordering::Release);
    SCREENSHOT_OVERLAY_DIRTY.store(false, Ordering::Release);
    SCREENSHOT_OVERLAY_ACTIVE.store(false, Ordering::Release);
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

/// Returns `true` while an external top-level window is in an active `EVENT_SYSTEM_MOVESIZE`
/// drag/resize modal loop (auto-self-heals if the tracked HWND vanished before `MOVESIZEEND`).
pub fn is_window_movesize_active() -> bool {
    if !WINDOW_MOVESIZE_ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    let raw = WINDOW_MOVESIZE_HWND.load(Ordering::Acquire);
    if raw == 0 || !unsafe { IsWindow(Some(HWND(raw as *mut c_void))) }.as_bool() {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        WINDOW_MOVESIZE_HWND.store(0, Ordering::Release);
        return false;
    }
    true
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

/// Takes the most recent top-level `HWND` whose size changed (e.g. maximize/restore/snap) or that
/// completed a user move/resize (`EVENT_SYSTEM_MOVESIZEEND`), returning `0` when none is pending.
pub fn take_pending_genie_recapture_hwnd() -> isize {
    PENDING_GENIE_RECAPTURE_HWND.swap(0, Ordering::AcqRel)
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

unsafe fn win_event_proc_inner(event: u32, hwnd: HWND) {
    let raw = hwnd.0 as isize;
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == current_process_id_cached() {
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
    if matches!(
        event,
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_FOREGROUND
    ) {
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

    // Zero-lock atomic fast check for real-time tray hover custom flyout / popup menu preemption.
    maybe_dispatch_tray_hover_win_event(event, pid, hwnd, raw);
    // Click-triggered MenuBar alignment (armed for 1000 ms after a tray click): a single atomic
    // load while inactive; aligns the owner's freshly shown `#32768` menu / popup beneath the
    // clicked icon on the clicked monitor (with bounded `LOCATIONCHANGE` re-correction).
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
        WINDOW_MOVESIZE_HWND.store(raw, Ordering::Release);
        WINDOW_MOVESIZE_ACTIVE.store(true, Ordering::Release);
        return;
    }
    if event == EVENT_SYSTEM_MOVESIZEEND
        || ((event == EVENT_OBJECT_DESTROY || event == EVENT_OBJECT_HIDE)
            && raw == WINDOW_MOVESIZE_HWND.load(Ordering::Acquire))
    {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        WINDOW_MOVESIZE_HWND.store(0, Ordering::Release);
    }

    // Strict zero-`EnumWindows` / zero-`DwmGetWindowAttribute` rule on `EVENT_OBJECT_LOCATIONCHANGE`:
    // only mark an `AtomicBool` dirty flag when the active foreground window itself changes rect
    // (e.g. `F11` fullscreen toggle), sampled on the main loop with `>= 120 ms` cooldown.
    if event == EVENT_OBJECT_LOCATIONCHANGE {
        if !WINDOW_MOVESIZE_ACTIVE.load(Ordering::Acquire) && hwnd == unsafe { GetForegroundWindow() }
        {
            FOREGROUND_LOCATION_DIRTY.store(true, Ordering::Release);
            post_geometry_event(event, hwnd);
        }
        return;
    }

    if event == EVENT_SYSTEM_FOREGROUND {
        EXTERNAL_FOREGROUND_ZORDER_DIRTY.store(true, Ordering::Release);
    }

    if is_focus_or_minimize_win_event(event) {
        enqueue_incremental_win_event(event, raw, pid);
        return;
    }

    match event {
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED => {
            if event == EVENT_OBJECT_CREATE && !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return;
            }
            if event == EVENT_OBJECT_CLOAKED {
                if !is_tracked_window_hwnd(raw) {
                    return;
                }
            } else {
                let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
                let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
                    .map(|h| !h.0.is_null())
                    .unwrap_or(false);
                if should_ignore_win_event_window(true, false, ex_style, has_owner, false) {
                    return;
                }
                let class_name = read_window_class(hwnd);
                if is_shell_desktop_or_taskbar_class(&class_name) {
                    return;
                }
            }
        }
        EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY => {
            if !is_tracked_window_hwnd(raw) {
                return;
            }
        }
        EVENT_OBJECT_NAMECHANGE if !is_tracked_window_hwnd(raw) => {
            let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
            let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
                .map(|h| !h.0.is_null())
                .unwrap_or(false);
            if should_ignore_win_event_window(is_visible, false, ex_style, has_owner, false)
                || unsafe { GetForegroundWindow() } != hwnd
            {
                return;
            }
        }
        EVENT_SYSTEM_MOVESIZEEND => {
            post_geometry_event(event, hwnd);
            return;
        }
        _ => {}
    }

    enqueue_incremental_win_event(event, raw, pid);
}
