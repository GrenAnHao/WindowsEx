use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, mpsc};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    CSIDL_BITBUCKET, SHCNE_ATTRIBUTES, SHCNE_CREATE, SHCNE_DELETE, SHCNE_FREESPACE, SHCNE_MKDIR,
    SHCNE_RENAMEFOLDER, SHCNE_RENAMEITEM, SHCNE_RMDIR, SHCNE_UPDATEDIR, SHCNE_UPDATEIMAGE,
    SHCNE_UPDATEITEM, SHCNRF_NewDelivery, SHCNRF_ShellLevel, SHChangeNotification_Lock,
    SHChangeNotification_Unlock, SHChangeNotifyDeregister, SHChangeNotifyEntry,
    SHChangeNotifyRegister, SHGetSpecialFolderLocation,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, CreateWindowExW, DefWindowProcW, DeregisterShellHookWindow, DestroyWindow,
    DispatchMessageW, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MENUPOPUPSTART,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND,
    EVENT_SYSTEM_MOVESIZESTART, EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE, GWLP_USERDATA,
    GetAncestor, GetForegroundWindow, GetMessageW, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, HSHELL_HIGHBIT, HSHELL_REDRAW, HSHELL_WINDOWACTIVATED,
    HSHELL_WINDOWCREATED, HSHELL_WINDOWDESTROYED, IsIconic, IsWindow, IsWindowVisible, KillTimer,
    MSG, OBJID_WINDOW, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterShellHookWindow,
    RegisterWindowMessageW, SetTimer, SetWindowLongPtrW, TranslateMessage, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_CLOSE, WM_DESTROY, WM_NCDESTROY, WM_PAINT, WM_TIMER, WM_USER,
    WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{BOOL, w};

use crate::raii::OwnedCoTaskMemPtr;
use crate::{ComGuard, Result, ShellWin32Error};

use super::enumerate::{
    DockOrderTracker, DockSnapshot, ForegroundInfo, PinnedShortcut, WindowFilterInput,
    enumerate_taskbar_windows, get_foreground_info, is_manageable_foreground_window,
    is_shell_desktop_or_taskbar_class, is_taskbar_eligible_window, read_dwm_cloaked,
    read_window_class,
};
use super::system_status::release_thread_audio_endpoint;

const WM_TRACKER_REFRESH: u32 = WM_USER + 0x201;
pub(super) const WM_TRACKER_WINEVENT: u32 = WM_USER + 0x202;
pub(super) const WM_TRACKER_GEOMETRY: u32 = WM_USER + 0x203;
pub(super) const WM_TRACKER_SHELL_CHANGE: u32 = WM_USER + 0x204;
pub(super) const REFRESH_TIMER_ID: usize = 1;
const LIFECYCLE_TIMER_ID: usize = 2;
pub(super) const GEOMETRY_TIMER_ID: usize = 3;
const SHELL_CHANGE_TIMER_ID: usize = 4;
const SHELL_CHANGE_FOLLOWUP_TIMER_ID: usize = 6;
const LIFECYCLE_SETTLE_TIMER_ID: usize = 7;
const FRAME_COALESCE_TIMER_ID: usize = 8;
const REFRESH_DEBOUNCE_MS: u32 = 45;
const LIFECYCLE_COALESCE_MS: u32 = 8;
const LIFECYCLE_SETTLE_MS: u32 = 65;
pub(super) const GEOMETRY_COALESCE_MS: u32 = 40;
const SHELL_CHANGE_COALESCE_MS: u32 = 25;
const SHELL_CHANGE_FOLLOWUP_MS: u32 = 180;
/// Single-frame coalescing window (`16 ms`, ~60 Hz) merging rapid bursts of
/// `EVENT_SYSTEM_MINIMIZESTART`, `EVENT_SYSTEM_MINIMIZEEND`, and `EVENT_SYSTEM_FOREGROUND`
/// into a single state evaluation with trailing-edge delivery so the final state is never lost.
pub const WINEVENT_FRAME_COALESCE_MS: u32 = 16;
const FRAME_BIT_FOREGROUND: u32 = 1 << 0;
const FRAME_BIT_MINIMIZE_START: u32 = 1 << 1;
const FRAME_BIT_MINIMIZE_END: u32 = 1 << 2;
pub(super) const HSHELL_RUDEAPPACTIVATED: u32 = HSHELL_WINDOWACTIVATED | HSHELL_HIGHBIT;
const HSHELL_FLASH: u32 = HSHELL_REDRAW | HSHELL_HIGHBIT;

/// Exact Win32 `SHELLHOOK` code for window attention flash (`HSHELL_REDRAW | HSHELL_HIGHBIT == 0x8006`).
pub const HSHELL_FLASH_CODE: u32 = HSHELL_FLASH;

/// Returns `true` strictly when a `SHELLHOOK` code is exact `HSHELL_FLASH` (`0x8006`),
/// rejecting plain `HSHELL_REDRAW` (`0x0006`) and all other shell hook codes.
#[inline]
pub const fn is_shell_flash_code(code: u32) -> bool {
    code == HSHELL_FLASH
}

/// Attention flash event emitted when a non-foreground window triggers exact `HSHELL_FLASH` (`0x8006`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowFlashEvent {
    pub hwnd: isize,
    /// Resolved Dock `app_id` owning `hwnd` if currently present in the live [`DockSnapshot`].
    pub app_id: Option<String>,
}

/// Resolves an incoming `HSHELL_FLASH` (`0x8006`) target `hwnd` against `snapshot`.
///
/// Returns `None` when `hwnd == 0`, when `hwnd` is the current foreground window, or when the
/// owning Dock app is already active/foreground (suppressing foreground flash noise).
pub fn resolve_flash_event_for_snapshot(
    snapshot: &DockSnapshot,
    hwnd: isize,
) -> Option<WindowFlashEvent> {
    if hwnd == 0 || snapshot.foreground.hwnd == hwnd {
        return None;
    }
    if let Some(app) = snapshot.apps.iter().find(|a| a.hwnds.contains(&hwnd)) {
        if app.is_active {
            return None;
        }
        return Some(WindowFlashEvent {
            hwnd,
            app_id: Some(app.app_id.clone()),
        });
    }
    Some(WindowFlashEvent { hwnd, app_id: None })
}


// ---------------------------------------------------------------------------
// Live Event Thread (`WindowTracker`)
// ---------------------------------------------------------------------------

type ChangeCallback = Arc<dyn Fn(&DockSnapshot) + Send + Sync>;
type GeometryCallback = Arc<dyn Fn() + Send + Sync>;
type ShellChangeCallback = Arc<dyn Fn() + Send + Sync>;
type FlashCallback = Arc<dyn Fn(&WindowFlashEvent) + Send + Sync>;

/// Real-time WinEvent preemption callback invoked by `WindowTracker`'s persistent `win_event_proc`
/// when a hovered tray icon's owning process (or a native `#32768` popup menu) emits
/// `EVENT_OBJECT_SHOW` (`0x8002`), `EVENT_OBJECT_LOCATIONCHANGE` (`0x800B`), or
/// `EVENT_SYSTEM_MENUPOPUPSTART` (`0x0006`): `(event, pid, hwnd)`.
pub type TrayHoverWinEventCallback = Arc<dyn Fn(u32, u32, isize) + Send + Sync>;

static ACTIVE_TRACKER_HWND: OnceLock<Mutex<isize>> = OnceLock::new();
static TRAY_HOVER_WATCH_PID: AtomicU32 = AtomicU32::new(0);
static TRAY_HOVER_WATCH_OWNER_HWND: AtomicIsize = AtomicIsize::new(0);
static TRAY_HOVER_WATCH_CB: OnceLock<Mutex<Option<TrayHoverWinEventCallback>>> = OnceLock::new();
static WINEVENT_DEBOUNCE_PENDING: AtomicBool = AtomicBool::new(false);
static WINEVENT_LIFECYCLE_PENDING: AtomicBool = AtomicBool::new(false);
static WINEVENT_GEOMETRY_PENDING: AtomicBool = AtomicBool::new(false);
static WINEVENT_FRAME_PENDING: AtomicBool = AtomicBool::new(false);
static WINEVENT_FRAME_EVENT_BITS: AtomicU32 = AtomicU32::new(0);
static WINEVENT_FRAME_FOREGROUND_HWND: AtomicIsize = AtomicIsize::new(0);

pub(super) fn tracker_hwnd_slot() -> &'static Mutex<isize> {
    ACTIVE_TRACKER_HWND.get_or_init(|| Mutex::new(0))
}

#[inline]
fn tray_hover_watch_cb_slot() -> &'static Mutex<Option<TrayHoverWinEventCallback>> {
    TRAY_HOVER_WATCH_CB.get_or_init(|| Mutex::new(None))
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
        EVENT_OBJECT_LOCATIONCHANGE => should_dispatch_tray_hover_winevent(
            event,
            watched_pid,
            0,
            pid,
            0,
            false,
        ),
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
        cb(event, pid, raw);
    }
}

/// Returns `true` for the focus / minimize-transition WinEvents (`EVENT_SYSTEM_MINIMIZESTART`,
/// `EVENT_SYSTEM_MINIMIZEEND`, `EVENT_SYSTEM_FOREGROUND`) that arrive in rapid same-frame bursts
/// (`< 16 ms`) and must be coalesced into a single evaluation.
#[inline]
pub const fn is_focus_or_minimize_win_event(event: u32) -> bool {
    matches!(
        event,
        EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND | EVENT_SYSTEM_FOREGROUND
    )
}

#[inline]
const fn frame_event_bit(event: u32) -> u32 {
    match event {
        EVENT_SYSTEM_FOREGROUND => FRAME_BIT_FOREGROUND,
        EVENT_SYSTEM_MINIMIZESTART => FRAME_BIT_MINIMIZE_START,
        EVENT_SYSTEM_MINIMIZEEND => FRAME_BIT_MINIMIZE_END,
        _ => 0,
    }
}

/// Aggregated flags merged inside a single `< 16 ms` WinEvent frame coalescing window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoalescedWinEventBatch {
    pub foreground: bool,
    pub minimize_start: bool,
    pub minimize_end: bool,
    pub last_foreground_hwnd: isize,
    pub merged_event_count: usize,
}

impl CoalescedWinEventBatch {
    #[inline]
    pub const fn is_empty(&self) -> bool {
        !self.foreground && !self.minimize_start && !self.minimize_end
    }

    #[inline]
    pub const fn has_minimize_transition(&self) -> bool {
        self.minimize_start || self.minimize_end
    }
}

/// Pure single-frame (`< 16 ms`) trailing-edge coalescer merging rapid bursts of
/// `EVENT_SYSTEM_MINIMIZESTART`, `EVENT_SYSTEM_MINIMIZEEND`, and `EVENT_SYSTEM_FOREGROUND` into
/// one state evaluation and callback pass without dropping the final state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinEventFrameCoalescer {
    window_ms: u64,
    window_start_ms: Option<u64>,
    pending: CoalescedWinEventBatch,
}

impl Default for WinEventFrameCoalescer {
    fn default() -> Self {
        Self::new(u64::from(WINEVENT_FRAME_COALESCE_MS))
    }
}

impl WinEventFrameCoalescer {
    #[inline]
    pub const fn new(window_ms: u64) -> Self {
        Self {
            window_ms,
            window_start_ms: None,
            pending: CoalescedWinEventBatch {
                foreground: false,
                minimize_start: false,
                minimize_end: false,
                last_foreground_hwnd: 0,
                merged_event_count: 0,
            },
        }
    }

    #[inline]
    pub const fn window_ms(&self) -> u64 {
        self.window_ms
    }

    #[inline]
    pub const fn is_timer_armed(&self) -> bool {
        self.window_start_ms.is_some()
    }

    #[inline]
    pub const fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Records a focus/minimize WinEvent arriving at `now_ms`.
    /// Returns `true` on the first event of a new `< window_ms` frame (caller should arm its
    /// `window_ms` trailing timer), and `false` when merged into an already-armed frame window.
    pub fn record_event(&mut self, event: u32, hwnd: isize, now_ms: u64) -> bool {
        let bits = frame_event_bit(event);
        if bits == 0 {
            return false;
        }
        let fg_hwnd = if event == EVENT_SYSTEM_FOREGROUND {
            hwnd
        } else {
            0
        };
        self.record_bits(bits, fg_hwnd, now_ms)
    }

    pub(crate) fn record_bits(&mut self, bits: u32, fg_hwnd: isize, now_ms: u64) -> bool {
        if bits == 0 {
            return false;
        }
        if (bits & FRAME_BIT_FOREGROUND) != 0 {
            self.pending.foreground = true;
            if fg_hwnd != 0 {
                self.pending.last_foreground_hwnd = fg_hwnd;
            }
        }
        if (bits & FRAME_BIT_MINIMIZE_START) != 0 {
            self.pending.minimize_start = true;
        }
        if (bits & FRAME_BIT_MINIMIZE_END) != 0 {
            self.pending.minimize_end = true;
        }
        self.pending.merged_event_count = self.pending.merged_event_count.saturating_add(1);

        if self.window_start_ms.is_none() {
            self.window_start_ms = Some(now_ms);
            true
        } else {
            false
        }
    }

    /// Clock-driven flush: returns `Some(batch)` once `now_ms` has elapsed `>= window_ms` since the
    /// first event of the current batch, resetting the coalescer cleanly for subsequent frames.
    pub fn poll_flush(&mut self, now_ms: u64) -> Option<CoalescedWinEventBatch> {
        let start = self.window_start_ms?;
        if now_ms.saturating_sub(start) < self.window_ms {
            return None;
        }
        self.flush_now()
    }

    /// Immediately flushes the accumulated batch when the OS frame timer (`FRAME_COALESCE_TIMER_ID`)
    /// expires.
    pub fn flush_now(&mut self) -> Option<CoalescedWinEventBatch> {
        self.window_start_ms = None;
        if self.pending.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.pending))
        }
    }
}

/// Pure leading + trailing coalescing state machine for high-frequency window geometry
/// notifications (`EVENT_OBJECT_LOCATIONCHANGE`, `EVENT_SYSTEM_MOVESIZEEND`, minimize).
#[derive(Debug, Default)]
pub(super) struct GeometryCoalescer {
    timer_armed: bool,
    trailing_dirty: bool,
}

impl GeometryCoalescer {
    /// Records an incoming geometry event. Returns `true` on the leading edge when the caller
    /// should invoke `on_geometry_change` immediately and arm `GEOMETRY_TIMER_ID`.
    pub(super) fn on_event(&mut self) -> bool {
        if !self.timer_armed {
            self.timer_armed = true;
            self.trailing_dirty = false;
            true
        } else {
            self.trailing_dirty = true;
            false
        }
    }

    /// Handles `GEOMETRY_TIMER_ID` expiry after `KillTimer`. Returns `true` when at least one
    /// event arrived while the timer was armed and a trailing callback is required.
    pub(super) fn on_timer_elapsed(&mut self) -> bool {
        self.timer_armed = false;
        if self.trailing_dirty {
            self.trailing_dirty = false;
            true
        } else {
            false
        }
    }
}

pub(super) struct TrackerMutableState {
    pub(super) pinned: Vec<PinnedShortcut>,
    pub(super) order_tracker: DockOrderTracker,
    pub(super) flashing_hwnds: HashSet<isize>,
    pub(super) timer_armed: bool,
    pub(super) shell_change_timer_armed: bool,
    pub(super) lifecycle_timer_armed: bool,
    pub(super) lifecycle_trailing_dirty: bool,
    pub(super) frame_coalescer: WinEventFrameCoalescer,
    pub(super) geometry_coalescer: GeometryCoalescer,
    pub(super) last_geometry_rects: HashMap<isize, (i32, i32, i32, i32)>,
}

static PENDING_GENIE_RECAPTURE_HWND: AtomicIsize = AtomicIsize::new(0);
static WINDOW_MOVESIZE_ACTIVE: AtomicBool = AtomicBool::new(false);
static WINDOW_MOVESIZE_HWND: AtomicIsize = AtomicIsize::new(0);
static CACHED_CURRENT_PID: AtomicU32 = AtomicU32::new(0);
static FOREGROUND_LOCATION_DIRTY: AtomicBool = AtomicBool::new(false);
static EXTERNAL_FOREGROUND_ZORDER_DIRTY: AtomicBool = AtomicBool::new(false);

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

/// Pure line-1 `WinEventProc` entry predicate rejecting `OBJID_CURSOR`, `OBJID_CARET`, child
/// control rearrangements (`id_child != CHILDID_SELF`), and null/invalid `HWND`s.
#[inline]
pub fn should_accept_winevent_entry(id_object: i32, id_child: i32, hwnd: HWND) -> bool {
    !(id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.is_invalid())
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

fn tracked_window_hwnds() -> &'static RwLock<HashSet<isize>> {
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

#[inline]
pub(super) fn should_ignore_win_event_window(
    is_visible: bool,
    is_iconic: bool,
    ex_style: u32,
    has_owner: bool,
    require_non_iconic: bool,
) -> bool {
    if !is_visible {
        return true;
    }
    if require_non_iconic && is_iconic {
        return true;
    }
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return true;
    }
    if has_owner && (ex_style & WS_EX_APPWINDOW.0) == 0 {
        return true;
    }
    false
}

/// Evaluates an incoming geometry rectangle for `target_raw` against `last_geometry_rects`.
/// Returns `(rect_changed, size_changed)`.
pub(super) fn record_geometry_rect_change(
    last_rects: &mut HashMap<isize, (i32, i32, i32, i32)>,
    target_raw: isize,
    rect: (i32, i32, i32, i32),
) -> (bool, bool) {
    if let Some((_, &prev)) = last_rects.get_key_value(&target_raw) {
        if prev == rect {
            return (false, false);
        }
        let prev_w = prev.2 - prev.0;
        let prev_h = prev.3 - prev.1;
        let next_w = rect.2 - rect.0;
        let next_h = rect.3 - rect.1;
        last_rects.insert(target_raw, rect);
        (true, prev_w != next_w || prev_h != next_h)
    } else {
        if last_rects.len() >= 256 {
            last_rects.retain(|&h, _| unsafe { IsWindow(Some(HWND(h as *mut c_void))) }.as_bool());
        }
        last_rects.insert(target_raw, rect);
        (true, true)
    }
}

pub(super) struct TrackerWindowState {
    pub(super) wm_shellhook: u32,
    pub(super) snapshot: Arc<RwLock<DockSnapshot>>,
    pub(super) on_change: Option<ChangeCallback>,
    pub(super) on_geometry_change: Option<GeometryCallback>,
    pub(super) on_shell_change: Option<ShellChangeCallback>,
    pub(super) on_flash: Option<FlashCallback>,
    pub(super) refresh_pending: Arc<AtomicBool>,
    pub(super) inner: RefCell<TrackerMutableState>,
}

pub(super) unsafe fn store_tracker_state(hwnd: HWND, state: Rc<TrackerWindowState>) {
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(state) as isize);
    }
}

unsafe fn borrow_tracker_state(hwnd: HWND) -> Option<Rc<TrackerWindowState>> {
    if hwnd.0.is_null() {
        return None;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrackerWindowState };
    if ptr.is_null() {
        return None;
    }
    unsafe {
        Rc::increment_strong_count(ptr);
        Some(Rc::from_raw(ptr))
    }
}

unsafe fn take_tracker_state(hwnd: HWND) -> Option<Rc<TrackerWindowState>> {
    if hwnd.0.is_null() {
        return None;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrackerWindowState };
    if ptr.is_null() {
        return None;
    }
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        Some(Rc::from_raw(ptr))
    }
}

fn invoke_tracker_callback<F: FnOnce()>(f: F) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
}

/// Live background tracker that listens to Win32 `SHELLHOOK` (`RegisterShellHookWindow`),
/// `SHChangeNotifyRegister` (live Recycle Bin / shell namespace updates), and `SetWinEventHook`
/// (`EVENT_SYSTEM_FOREGROUND`, `EVENT_OBJECT_CREATE`/`DESTROY`/`SHOW`/`HIDE`,
/// `EVENT_OBJECT_NAMECHANGE`, `EVENT_OBJECT_CLOAKED`/`UNCLOAKED`, `EVENT_SYSTEM_MOVESIZEEND`,
/// `EVENT_SYSTEM_MINIMIZESTART`/`END`, `EVENT_OBJECT_LOCATIONCHANGE`) and maintains an up-to-date
/// [`DockSnapshot`].
pub struct WindowTracker {
    pub(super) hwnd: isize,
    snapshot: Arc<RwLock<DockSnapshot>>,
    refresh_pending: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl WindowTracker {
    /// Starts the background Shell Hook + WinEvent tracker thread.
    pub fn start() -> Result<Self> {
        Self::start_internal(None, None, None, None)
    }

    /// Starts the background tracker thread and invokes `on_change` whenever the
    /// live window list or foreground app changes.
    pub fn start_with_callback<F>(on_change: F) -> Result<Self>
    where
        F: Fn(&DockSnapshot) + Send + Sync + 'static,
    {
        Self::start_internal(Some(Arc::new(on_change)), None, None, None)
    }

    /// Starts the background tracker thread with both a snapshot change callback (`on_change`)
    /// and a lightweight leading+trailing coalesced geometry callback (`on_geometry_change`)
    /// invoked when external top-level windows move, resize, maximize, restore, or minimize.
    pub fn start_with_callbacks<F, G>(on_change: F, on_geometry_change: G) -> Result<Self>
    where
        F: Fn(&DockSnapshot) + Send + Sync + 'static,
        G: Fn() + Send + Sync + 'static,
    {
        Self::start_internal(
            Some(Arc::new(on_change)),
            Some(Arc::new(on_geometry_change)),
            None,
            None,
        )
    }

    /// Starts the background tracker thread with snapshot (`on_change`), geometry
    /// (`on_geometry_change`), and real-time shell namespace / Recycle Bin (`on_shell_change`)
    /// callbacks.
    pub fn start_with_all_callbacks<F, G, H>(
        on_change: F,
        on_geometry_change: G,
        on_shell_change: H,
    ) -> Result<Self>
    where
        F: Fn(&DockSnapshot) + Send + Sync + 'static,
        G: Fn() + Send + Sync + 'static,
        H: Fn() + Send + Sync + 'static,
    {
        Self::start_internal(
            Some(Arc::new(on_change)),
            Some(Arc::new(on_geometry_change)),
            Some(Arc::new(on_shell_change)),
            None,
        )
    }

    /// Starts the background tracker thread with snapshot (`on_change`), geometry
    /// (`on_geometry_change`), shell namespace (`on_shell_change`), and exact `HSHELL_FLASH`
    /// (`0x8006`) attention alert (`on_flash`) callbacks.
    pub fn start_with_all_callbacks_and_flash<F, G, H, K>(
        on_change: F,
        on_geometry_change: G,
        on_shell_change: H,
        on_flash: K,
    ) -> Result<Self>
    where
        F: Fn(&DockSnapshot) + Send + Sync + 'static,
        G: Fn() + Send + Sync + 'static,
        H: Fn() + Send + Sync + 'static,
        K: Fn(&WindowFlashEvent) + Send + Sync + 'static,
    {
        Self::start_internal(
            Some(Arc::new(on_change)),
            Some(Arc::new(on_geometry_change)),
            Some(Arc::new(on_shell_change)),
            Some(Arc::new(on_flash)),
        )
    }

    fn start_internal(
        on_change: Option<ChangeCallback>,
        on_geometry_change: Option<GeometryCallback>,
        on_shell_change: Option<ShellChangeCallback>,
        on_flash: Option<FlashCallback>,
    ) -> Result<Self> {
        let snapshot = Arc::new(RwLock::new(DockSnapshot::default()));
        let snap_clone = Arc::clone(&snapshot);
        let refresh_pending = Arc::new(AtomicBool::new(false));
        let refresh_clone = Arc::clone(&refresh_pending);
        let (tx, rx) = mpsc::sync_channel::<Result<isize>>(1);

        let join_handle = thread::Builder::new()
            .name("shell-win32-window-tracker".into())
            .spawn(move || {
                run_tracker_thread(
                    snap_clone,
                    on_change,
                    on_geometry_change,
                    on_shell_change,
                    on_flash,
                    refresh_clone,
                    tx,
                );
            })
            .map_err(|e| ShellWin32Error::InvalidState(format!("spawn tracker thread: {e}")))?;

        match rx.recv() {
            Ok(Ok(hwnd)) => Ok(Self {
                hwnd,
                snapshot,
                refresh_pending,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(ShellWin32Error::InvalidState(
                    "window tracker thread terminated during startup".into(),
                ))
            }
        }
    }

    /// Returns a cloned snapshot of the current Dock entries and foreground app.
    pub fn snapshot(&self) -> DockSnapshot {
        self.snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns the current foreground app info.
    pub fn foreground(&self) -> ForegroundInfo {
        self.snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .foreground
            .clone()
    }

    /// Triggers an immediate asynchronous rescan on the tracker thread (including
    /// reloading pinned shortcuts if `reload_pinned` is true, coalesced when already pending).
    pub fn refresh_now(&self, reload_pinned: bool) {
        if self.hwnd != 0
            && (reload_pinned
                || self
                    .refresh_pending
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok())
        {
            let posted = unsafe {
                PostMessageW(
                    Some(HWND(self.hwnd as *mut c_void)),
                    WM_TRACKER_REFRESH,
                    WPARAM(usize::from(reload_pinned)),
                    LPARAM(0),
                )
            };
            if posted.is_err() {
                self.refresh_pending.store(false, Ordering::Release);
            }
        }
    }
}

impl Drop for WindowTracker {
    fn drop(&mut self) {
        if self.hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self.hwnd as *mut c_void)),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

fn register_recycle_bin_shell_notify(hwnd: HWND) -> u32 {
    let bitbucket_pidl_raw: *mut ITEMIDLIST =
        unsafe { SHGetSpecialFolderLocation(Some(hwnd), CSIDL_BITBUCKET as i32) }
            .unwrap_or(std::ptr::null_mut());
    let Some(bitbucket_pidl) = OwnedCoTaskMemPtr::from_raw(bitbucket_pidl_raw) else {
        return 0;
    };

    // Scope strictly to `CSIDL_BITBUCKET` (`fRecursive = FALSE`) with `SHCNRF_ShellLevel` and
    // Recycle Bin item/image events only — never `pidl = NULL`, `SHCNRF_InterruptLevel`, or
    // `SHCNE_ALLEVENTS`, which spawn ~120 directory-watcher threadpool handles and self-trigger on
    // every `%TEMP%` / `%APPDATA%` write.
    let entry = SHChangeNotifyEntry {
        pidl: bitbucket_pidl.0,
        fRecursive: BOOL(0),
    };
    let events = (SHCNE_UPDATEIMAGE
        | SHCNE_UPDATEITEM
        | SHCNE_UPDATEDIR
        | SHCNE_ATTRIBUTES
        | SHCNE_FREESPACE
        | SHCNE_CREATE
        | SHCNE_DELETE
        | SHCNE_MKDIR
        | SHCNE_RMDIR
        | SHCNE_RENAMEITEM
        | SHCNE_RENAMEFOLDER)
        .0 as i32;
    unsafe {
        SHChangeNotifyRegister(
            hwnd,
            SHCNRF_ShellLevel | SHCNRF_NewDelivery,
            events,
            WM_TRACKER_SHELL_CHANGE,
            1,
            &entry,
        )
    }
}

/// Zero-`OpenProcess` fast scan collecting the live set of taskbar-eligible top-level `HWND`s
/// so `needs_liveness_rescan` catches both newly opened and closed elevated (`High IL`) or
/// DWM-cloaked windows within `<= 250ms` even when UIPI blocks `SetWinEventHook`.
fn collect_live_taskbar_hwnd_set() -> HashSet<isize> {
    struct Ctx {
        self_pid: u32,
        out: HashSet<isize>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        if hwnd.0.is_null() {
            return BOOL(1);
        }
        let raw = hwnd.0 as isize;
        let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        let app_hidden = crate::dock_click::is_hwnd_app_hidden(raw);
        if !is_visible && !app_hidden {
            return BOOL(1);
        }
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| !h.0.is_null())
            .unwrap_or(false);
        let cloaked = read_dwm_cloaked(hwnd);
        if cloaked != 0 {
            return BOOL(1);
        }
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || pid == ctx.self_pid {
            return BOOL(1);
        }
        let class_name = read_window_class(hwnd);
        let filter = WindowFilterInput {
            is_visible: true,
            has_owner,
            ex_style,
            cloaked,
            is_own_process: false,
            class_name: &class_name,
        };
        if is_taskbar_eligible_window(&filter) {
            ctx.out.insert(raw);
        }
        BOOL(1)
    }

    let mut ctx = Ctx {
        self_pid: unsafe { GetCurrentProcessId() },
        out: HashSet::with_capacity(32),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.out
}

pub(super) fn needs_liveness_rescan(snapshot: &RwLock<DockSnapshot>) -> bool {
    if crate::dock_click::prune_dead_app_hidden_hwnds() > 0 {
        return true;
    }
    let Ok(guard) = snapshot.read() else {
        return false;
    };
    let mut tracked_count = 0usize;
    for app in &guard.apps {
        for win in &app.windows {
            if win.hwnd == 0 {
                continue;
            }
            tracked_count += 1;
            let h = HWND(win.hwnd as *mut c_void);
            let is_vis = unsafe { IsWindowVisible(h) }.as_bool();
            let app_hidden = crate::dock_click::is_hwnd_app_hidden(win.hwnd);
            if !unsafe { IsWindow(Some(h)) }.as_bool()
                || (!is_vis && !app_hidden)
                || unsafe { IsIconic(h) }.as_bool() != win.is_minimized
                || read_dwm_cloaked(h) != 0
            {
                return true;
            }
        }
    }

    let live_set = collect_live_taskbar_hwnd_set();
    if live_set.len() != tracked_count {
        return true;
    }
    for app in &guard.apps {
        for win in &app.windows {
            if win.hwnd != 0 && !live_set.contains(&win.hwnd) {
                return true;
            }
        }
    }

    let fg_raw = unsafe { GetForegroundWindow() };
    if !fg_raw.0.is_null() && crate::explorer_guard::is_own_process_hwnd(fg_raw) {
        // While our own shell overlay (Popover / MenuBar / Spotlight / Dock) momentarily holds
        // Win32 focus, keep the tracked external foreground app unless it became ineligible.
        return guard.foreground.hwnd != 0
            && !is_manageable_foreground_window(guard.foreground.hwnd);
    }
    let live_fg = if fg_raw.0.is_null() {
        0
    } else {
        let root = unsafe { GetAncestor(fg_raw, GA_ROOT) };
        let target = if root.0.is_null() { fg_raw } else { root };
        let target_raw = target.0 as isize;
        if is_manageable_foreground_window(target_raw) {
            target_raw
        } else {
            0
        }
    };
    live_fg != guard.foreground.hwnd
}

fn run_tracker_thread(
    snapshot: Arc<RwLock<DockSnapshot>>,
    on_change: Option<ChangeCallback>,
    on_geometry_change: Option<GeometryCallback>,
    on_shell_change: Option<ShellChangeCallback>,
    on_flash: Option<FlashCallback>,
    refresh_pending: Arc<AtomicBool>,
    tx: mpsc::SyncSender<Result<isize>>,
) {
    let _com = ComGuard::init_sta();
    let class_name = w!("RuneMacShellWindowTracker");
    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };

    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tracker_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }

    // Must be a real top-level hidden window (not HWND_MESSAGE) for RegisterShellHookWindow.
    let hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("RuneMacShellWindowTrackerHost"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    } {
        Ok(h) if !h.0.is_null() => h,
        Ok(_) => {
            let _ = tx.send(Err(ShellWin32Error::InvalidState(
                "CreateWindowExW returned null HWND".into(),
            )));
            return;
        }
        Err(e) => {
            let _ = tx.send(Err(ShellWin32Error::win32("CreateWindowExW(Tracker)", e)));
            return;
        }
    };

    let wm_shellhook = unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) };
    let shell_hook_registered = unsafe { RegisterShellHookWindow(hwnd) }.as_bool();
    let want_shell_notify = on_shell_change.is_some();

    let pinned = crate::dock_store::PinStore::load_or_seed().pins().to_vec();
    WINEVENT_DEBOUNCE_PENDING.store(false, Ordering::Release);
    WINEVENT_LIFECYCLE_PENDING.store(false, Ordering::Release);
    WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
    WINEVENT_FRAME_PENDING.store(false, Ordering::Release);
    WINEVENT_FRAME_EVENT_BITS.store(0, Ordering::Release);
    WINEVENT_FRAME_FOREGROUND_HWND.store(0, Ordering::Release);
    FOREGROUND_LOCATION_DIRTY.store(false, Ordering::Release);
    EXTERNAL_FOREGROUND_ZORDER_DIRTY.store(false, Ordering::Release);
    let state = Rc::new(TrackerWindowState {
        wm_shellhook,
        snapshot,
        on_change,
        on_geometry_change,
        on_shell_change,
        on_flash,
        refresh_pending,
        inner: RefCell::new(TrackerMutableState {
            pinned,
            order_tracker: DockOrderTracker::new(),
            flashing_hwnds: HashSet::new(),
            timer_armed: false,
            shell_change_timer_armed: false,
            lifecycle_timer_armed: false,
            lifecycle_trailing_dirty: false,
            frame_coalescer: WinEventFrameCoalescer::default(),
            geometry_coalescer: GeometryCoalescer::default(),
            last_geometry_rects: HashMap::new(),
        }),
    });
    unsafe {
        store_tracker_state(hwnd, Rc::clone(&state));
    }

    let shell_notify_id = if want_shell_notify {
        register_recycle_bin_shell_notify(hwnd)
    } else {
        0
    };

    let raw_hwnd = hwnd.0 as isize;
    {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        WINDOW_MOVESIZE_HWND.store(0, Ordering::Release);
        let mut slot = tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
        *slot = raw_hwnd;
    }

    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let hook_fg = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_show_hide = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_CREATE,
            EVENT_OBJECT_HIDE,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_name = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_NAMECHANGE,
            EVENT_OBJECT_NAMECHANGE,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_cloak = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_UNCLOAKED,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_movesize = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_MOVESIZESTART,
            EVENT_SYSTEM_MOVESIZEEND,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_minimize = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZEEND,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_location = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_LOCATIONCHANGE,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    let hook_menu_popup = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_MENUPOPUPSTART,
            EVENT_SYSTEM_MENUPOPUPSTART,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };

    // Perform initial synchronous scan before signalling readiness, then drop the local strong
    // count so `GWLP_USERDATA` holds the sole steady-state `Rc<TrackerWindowState>`.
    recompute_snapshot(&state, false);
    drop(state);
    let _ = tx.send(Ok(raw_hwnd));

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Cleanup hooks, timers, and shell registrations BEFORE destroying `hwnd` so
    // `DeregisterShellHookWindow(hwnd)` and `GetWindowLongPtrW(hwnd, GWLP_USERDATA)` operate on a
    // live window handle and `Rc<TrackerWindowState>` is deterministically freed.
    unsafe {
        if !hook_fg.0.is_null() {
            let _ = UnhookWinEvent(hook_fg);
        }
        if !hook_show_hide.0.is_null() {
            let _ = UnhookWinEvent(hook_show_hide);
        }
        if !hook_name.0.is_null() {
            let _ = UnhookWinEvent(hook_name);
        }
        if !hook_cloak.0.is_null() {
            let _ = UnhookWinEvent(hook_cloak);
        }
        if !hook_movesize.0.is_null() {
            let _ = UnhookWinEvent(hook_movesize);
        }
        if !hook_minimize.0.is_null() {
            let _ = UnhookWinEvent(hook_minimize);
        }
        if !hook_location.0.is_null() {
            let _ = UnhookWinEvent(hook_location);
        }
        if !hook_menu_popup.0.is_null() {
            let _ = UnhookWinEvent(hook_menu_popup);
        }
        let _ = KillTimer(Some(hwnd), LIFECYCLE_SETTLE_TIMER_ID);
        let _ = KillTimer(Some(hwnd), FRAME_COALESCE_TIMER_ID);
        let _ = KillTimer(Some(hwnd), SHELL_CHANGE_FOLLOWUP_TIMER_ID);
        let _ = KillTimer(Some(hwnd), REFRESH_TIMER_ID);
        let _ = KillTimer(Some(hwnd), LIFECYCLE_TIMER_ID);
        let _ = KillTimer(Some(hwnd), GEOMETRY_TIMER_ID);
        let _ = KillTimer(Some(hwnd), SHELL_CHANGE_TIMER_ID);
        if shell_notify_id != 0 {
            let _ = SHChangeNotifyDeregister(shell_notify_id);
        }
        if shell_hook_registered {
            let _ = DeregisterShellHookWindow(hwnd);
        }
    }
    {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        WINDOW_MOVESIZE_HWND.store(0, Ordering::Release);
        let mut slot = tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
        if *slot == raw_hwnd {
            *slot = 0;
        }
    }
    unsafe {
        if IsWindow(Some(hwnd)).as_bool() {
            let reclaimed = take_tracker_state(hwnd);
            let _ = DestroyWindow(hwnd);
            drop(reclaimed);
        }
    }
    release_thread_audio_endpoint();
    crate::tray::release_thread_tray_uia();
}

#[inline]
pub(super) fn is_lifecycle_win_event(event: u32) -> bool {
    matches!(
        event,
        EVENT_SYSTEM_FOREGROUND
            | EVENT_OBJECT_DESTROY
            | EVENT_OBJECT_SHOW
            | EVENT_OBJECT_HIDE
            | EVENT_OBJECT_CLOAKED
            | EVENT_OBJECT_UNCLOAKED
    )
}

#[inline]
pub(super) fn is_geometry_win_event(event: u32) -> bool {
    matches!(
        event,
        EVENT_OBJECT_LOCATIONCHANGE
            | EVENT_SYSTEM_MOVESIZEEND
            | EVENT_SYSTEM_MINIMIZESTART
            | EVENT_SYSTEM_MINIMIZEEND
    )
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

unsafe extern "system" fn win_event_proc(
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
    let raw = hwnd.0 as isize;
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == current_process_id_cached() {
        return;
    }
    let tracked_teardown =
        (event == EVENT_OBJECT_DESTROY || event == EVENT_OBJECT_HIDE) && is_tracked_window_hwnd(raw);
    if !tracked_teardown && (pid == 0 || unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd) {
        return;
    }

    // Zero-lock atomic fast check for real-time tray hover custom flyout / popup menu preemption.
    maybe_dispatch_tray_hover_win_event(event, pid, hwnd, raw);
    // Click-triggered MenuBar alignment (armed for 350 ms after a tray click): a single atomic
    // load while inactive; moves the owner's freshly shown `#32768` menu / popup below the
    // MenuBar strictly once per HWND (zero-loop).
    if event == EVENT_SYSTEM_MENUPOPUPSTART || event == EVENT_OBJECT_SHOW {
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
        if hwnd == unsafe { GetForegroundWindow() } {
            FOREGROUND_LOCATION_DIRTY.store(true, Ordering::Release);
        }
        return;
    }

    if event == EVENT_SYSTEM_FOREGROUND {
        EXTERNAL_FOREGROUND_ZORDER_DIRTY.store(true, Ordering::Release);
    }

    if is_focus_or_minimize_win_event(event) {
        if event == EVENT_SYSTEM_FOREGROUND && raw != 0 {
            WINEVENT_FRAME_FOREGROUND_HWND.store(raw, Ordering::Release);
        }
        WINEVENT_FRAME_EVENT_BITS.fetch_or(frame_event_bit(event), Ordering::AcqRel);
        if WINEVENT_FRAME_PENDING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let target_raw = *tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
            if target_raw != 0 {
                let posted = unsafe {
                    PostMessageW(
                        Some(HWND(target_raw as *mut c_void)),
                        WM_TRACKER_WINEVENT,
                        WPARAM(event as usize),
                        LPARAM(raw),
                    )
                };
                if posted.is_err() {
                    WINEVENT_FRAME_PENDING.store(false, Ordering::Release);
                }
            } else {
                WINEVENT_FRAME_PENDING.store(false, Ordering::Release);
            }
        }
        return;
    }

    match event {
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED => {
            if event == EVENT_OBJECT_CREATE && !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return;
            }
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
        _ => {}
    }
    let latch = if is_lifecycle_win_event(event) {
        &WINEVENT_LIFECYCLE_PENDING
    } else {
        &WINEVENT_DEBOUNCE_PENDING
    };
    if latch
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        if is_geometry_win_event(event) {
            post_geometry_event(event, hwnd);
        }
        return;
    }
    let target_raw = *tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
    if target_raw != 0 {
        let posted = unsafe {
            PostMessageW(
                Some(HWND(target_raw as *mut c_void)),
                WM_TRACKER_WINEVENT,
                WPARAM(event as usize),
                LPARAM(raw),
            )
        };
        if posted.is_err() {
            latch.store(false, Ordering::Release);
            if is_geometry_win_event(event) {
                post_geometry_event(event, hwnd);
            }
        }
    } else {
        latch.store(false, Ordering::Release);
    }
}

unsafe fn trigger_fast_lifecycle_sync(hwnd: HWND, state: &TrackerWindowState) {
    let run_leading = {
        let mut inner = state.inner.borrow_mut();
        if !inner.lifecycle_timer_armed {
            inner.lifecycle_timer_armed = true;
            inner.lifecycle_trailing_dirty = false;
            true
        } else {
            inner.lifecycle_trailing_dirty = true;
            false
        }
    };
    if run_leading {
        recompute_snapshot(state, true);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
            || unsafe { SetTimer(Some(hwnd), LIFECYCLE_TIMER_ID, LIFECYCLE_COALESCE_MS, None) } == 0
        {
            state.inner.borrow_mut().lifecycle_timer_armed = false;
        }
    }
    // Schedule a one-shot 65ms post-lifecycle settle check so apps that finish `SW_HIDE` /
    // teardown tens of milliseconds after an initial close/minimize click sync immediately.
    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        unsafe {
            let _ = SetTimer(
                Some(hwnd),
                LIFECYCLE_SETTLE_TIMER_ID,
                LIFECYCLE_SETTLE_MS,
                None,
            );
        }
    }
}

unsafe fn trigger_geometry_change(hwnd: HWND, state: &TrackerWindowState) {
    let Some(ref cb) = state.on_geometry_change else {
        return;
    };
    let fire_leading = state.inner.borrow_mut().geometry_coalescer.on_event();
    if fire_leading {
        invoke_tracker_callback(|| cb());
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
            || unsafe { SetTimer(Some(hwnd), GEOMETRY_TIMER_ID, GEOMETRY_COALESCE_MS, None) } == 0
        {
            state.inner.borrow_mut().geometry_coalescer.timer_armed = false;
        }
    }
}

unsafe fn schedule_debounced_refresh(hwnd: HWND, state: &TrackerWindowState) {
    let should_arm = {
        let mut inner = state.inner.borrow_mut();
        if !inner.timer_armed {
            inner.timer_armed = true;
            true
        } else {
            false
        }
    };
    if should_arm
        && (!unsafe { IsWindow(Some(hwnd)) }.as_bool()
            || unsafe { SetTimer(Some(hwnd), REFRESH_TIMER_ID, REFRESH_DEBOUNCE_MS, None) } == 0)
    {
        state.inner.borrow_mut().timer_armed = false;
    }
}

fn recompute_snapshot(state: &TrackerWindowState, notify: bool) {
    let running = enumerate_taskbar_windows();
    let raw_fg = unsafe { GetForegroundWindow() };
    let mut foreground = get_foreground_info();
    if foreground.hwnd == 0
        && !raw_fg.0.is_null()
        && crate::explorer_guard::is_own_process_hwnd(raw_fg)
        && let Ok(prev) = state.snapshot.read()
        && prev.foreground.hwnd != 0
        && is_manageable_foreground_window(prev.foreground.hwnd)
    {
        // Preserve the previously focused external app while our own MenuBar / Popover /
        // Spotlight window momentarily holds focus, so `Window` menu items stay bound to it.
        foreground = prev.foreground.clone();
    }

    let apps = {
        let mut inner = state.inner.borrow_mut();
        // Prune closed HWNDs from flashing set.
        inner
            .flashing_hwnds
            .retain(|&raw| running.iter().any(|w| w.hwnd == raw));
        if foreground.hwnd != 0 {
            inner.flashing_hwnds.remove(&foreground.hwnd);
        }

        let TrackerMutableState {
            ref pinned,
            ref mut order_tracker,
            ref flashing_hwnds,
            ..
        } = *inner;
        order_tracker.merge(pinned, &running, foreground.hwnd, flashing_hwnds)
    };

    let updated = {
        if let Ok(mut tracked) = tracked_window_hwnds().write() {
            tracked.clear();
            for app in &apps {
                for w in &app.windows {
                    if w.hwnd != 0 {
                        tracked.insert(w.hwnd);
                    }
                }
            }
            if foreground.hwnd != 0 {
                tracked.insert(foreground.hwnd);
            }
        }
        let mut guard = state.snapshot.write().unwrap_or_else(|e| e.into_inner());
        let changed = guard.apps != apps || guard.foreground != foreground;
        if changed || guard.revision == 0 {
            guard.apps = apps;
            guard.foreground = foreground;
            guard.revision = guard.revision.saturating_add(1);
            Some(guard.clone())
        } else {
            None
        }
    };

    if notify
        && let (Some(snap), Some(cb)) = (updated, state.on_change.as_ref())
    {
        invoke_tracker_callback(|| cb(&snap));
    }
}

pub(super) unsafe extern "system" fn tracker_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCDESTROY {
        let _ = unsafe { take_tracker_state(hwnd) };
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    if let Some(state) = unsafe { borrow_tracker_state(hwnd) }
        && msg == state.wm_shellhook
        && state.wm_shellhook != 0
    {
        let code = wparam.0 as u32;
        let target_hwnd = lparam.0;
        match code {
            HSHELL_FLASH => {
                if target_hwnd != 0 {
                    let live_fg = unsafe { GetForegroundWindow() }.0 as isize;
                    if live_fg != target_hwnd {
                        state.inner.borrow_mut().flashing_hwnds.insert(target_hwnd);
                        let mut flash_event = {
                            let guard = state.snapshot.read().unwrap_or_else(|e| e.into_inner());
                            resolve_flash_event_for_snapshot(&guard, target_hwnd)
                        };
                        if let Some(ref ev) = flash_event
                            && ev.app_id.is_none()
                        {
                            recompute_snapshot(&state, true);
                            let guard = state.snapshot.read().unwrap_or_else(|e| e.into_inner());
                            flash_event = resolve_flash_event_for_snapshot(&guard, target_hwnd);
                        }
                        if let (Some(ev), Some(cb)) = (flash_event, state.on_flash.as_ref()) {
                            invoke_tracker_callback(|| cb(&ev));
                        }
                    }
                }
                unsafe { schedule_debounced_refresh(hwnd, &state) };
            }
            HSHELL_WINDOWACTIVATED | HSHELL_RUDEAPPACTIVATED => {
                if target_hwnd != 0 {
                    state.inner.borrow_mut().flashing_hwnds.remove(&target_hwnd);
                }
                unsafe { trigger_fast_lifecycle_sync(hwnd, &state) };
            }
            HSHELL_WINDOWCREATED | HSHELL_WINDOWDESTROYED => {
                if code == HSHELL_WINDOWDESTROYED && target_hwnd != 0 {
                    state.inner.borrow_mut().flashing_hwnds.remove(&target_hwnd);
                }
                unsafe { trigger_fast_lifecycle_sync(hwnd, &state) };
            }
            HSHELL_REDRAW => {
                unsafe { schedule_debounced_refresh(hwnd, &state) };
            }
            _ => {}
        }
        return LRESULT(0);
    }

    match msg {
        WM_TRACKER_GEOMETRY => {
            WINEVENT_GEOMETRY_PENDING.store(false, Ordering::Release);
            let event = wparam.0 as u32;
            let target_raw = lparam.0;
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                if target_raw != 0 && event == EVENT_OBJECT_LOCATIONCHANGE {
                    let target = HWND(target_raw as *mut c_void);
                    let mut rc = RECT::default();
                    if unsafe { GetWindowRect(target, &mut rc) }.is_err() {
                        return LRESULT(0);
                    }
                    let rect = (rc.left, rc.top, rc.right, rc.bottom);
                    let (rect_changed, size_changed) = {
                        let mut inner = state.inner.borrow_mut();
                        record_geometry_rect_change(&mut inner.last_geometry_rects, target_raw, rect)
                    };
                    if !rect_changed {
                        return LRESULT(0);
                    }
                    if size_changed {
                        PENDING_GENIE_RECAPTURE_HWND.store(target_raw, Ordering::Release);
                    }
                } else if target_raw != 0 && event == EVENT_SYSTEM_MOVESIZEEND {
                    PENDING_GENIE_RECAPTURE_HWND.store(target_raw, Ordering::Release);
                }
                unsafe { trigger_geometry_change(hwnd, &state) };
            }
            LRESULT(0)
        }
        WM_TRACKER_WINEVENT => {
            let event = wparam.0 as u32;
            let target_raw = lparam.0;
            if is_focus_or_minimize_win_event(event) {
                WINEVENT_FRAME_PENDING.store(false, Ordering::Release);
                let mut bits = WINEVENT_FRAME_EVENT_BITS.swap(0, Ordering::AcqRel);
                bits |= frame_event_bit(event);
                let mut fg_hwnd = WINEVENT_FRAME_FOREGROUND_HWND.swap(0, Ordering::AcqRel);
                if event == EVENT_SYSTEM_FOREGROUND && target_raw != 0 {
                    fg_hwnd = target_raw;
                }
                if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                    let should_arm = {
                        let mut inner = state.inner.borrow_mut();
                        if fg_hwnd != 0 {
                            inner.flashing_hwnds.remove(&fg_hwnd);
                        }
                        inner.frame_coalescer.record_bits(bits, fg_hwnd, 0)
                    };
                    if should_arm {
                        let armed = unsafe { IsWindow(Some(hwnd)) }.as_bool()
                            && unsafe {
                                SetTimer(
                                    Some(hwnd),
                                    FRAME_COALESCE_TIMER_ID,
                                    WINEVENT_FRAME_COALESCE_MS,
                                    None,
                                )
                            } != 0;
                        if !armed {
                            let batch = state.inner.borrow_mut().frame_coalescer.flush_now();
                            if let Some(batch) = batch {
                                recompute_snapshot(&state, true);
                                if batch.has_minimize_transition()
                                    && let Some(ref cb) = state.on_geometry_change
                                {
                                    invoke_tracker_callback(|| cb());
                                }
                            }
                        }
                    }
                }
                return LRESULT(0);
            }
            if is_lifecycle_win_event(event) {
                WINEVENT_LIFECYCLE_PENDING.store(false, Ordering::Release);
            } else {
                WINEVENT_DEBOUNCE_PENDING.store(false, Ordering::Release);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                if is_lifecycle_win_event(event) {
                    unsafe { trigger_fast_lifecycle_sync(hwnd, &state) };
                } else {
                    unsafe { schedule_debounced_refresh(hwnd, &state) };
                    if is_geometry_win_event(event) {
                        if event == EVENT_SYSTEM_MOVESIZEEND && target_raw != 0 {
                            let mut rc = RECT::default();
                            if unsafe { GetWindowRect(HWND(target_raw as *mut c_void), &mut rc) }
                                .is_ok()
                            {
                                let mut inner = state.inner.borrow_mut();
                                let _ = record_geometry_rect_change(
                                    &mut inner.last_geometry_rects,
                                    target_raw,
                                    (rc.left, rc.top, rc.right, rc.bottom),
                                );
                            }
                            PENDING_GENIE_RECAPTURE_HWND.store(target_raw, Ordering::Release);
                        }
                        unsafe { trigger_geometry_change(hwnd, &state) };
                    }
                }
            }
            LRESULT(0)
        }
        WM_TRACKER_REFRESH => {
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                state.refresh_pending.store(false, Ordering::Release);
                if wparam.0 != 0 {
                    let fresh_pins = crate::dock_store::PinStore::load_or_seed().pins().to_vec();
                    state.inner.borrow_mut().pinned = fresh_pins;
                }
                recompute_snapshot(&state, true);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == FRAME_COALESCE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), FRAME_COALESCE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                let batch = state.inner.borrow_mut().frame_coalescer.flush_now();
                if let Some(batch) = batch {
                    recompute_snapshot(&state, true);
                    if batch.has_minimize_transition()
                        && let Some(ref cb) = state.on_geometry_change
                    {
                        invoke_tracker_callback(|| cb());
                    }
                    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                        unsafe {
                            let _ = SetTimer(
                                Some(hwnd),
                                LIFECYCLE_SETTLE_TIMER_ID,
                                LIFECYCLE_SETTLE_MS,
                                None,
                            );
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == LIFECYCLE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), LIFECYCLE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                let run_trailing = {
                    let mut inner = state.inner.borrow_mut();
                    inner.lifecycle_timer_armed = false;
                    std::mem::replace(&mut inner.lifecycle_trailing_dirty, false)
                };
                if run_trailing {
                    recompute_snapshot(&state, true);
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == GEOMETRY_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), GEOMETRY_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                let fire_trailing = state.inner.borrow_mut().geometry_coalescer.on_timer_elapsed();
                if fire_trailing
                    && let Some(ref cb) = state.on_geometry_change
                {
                    invoke_tracker_callback(|| cb());
                }
            }
            LRESULT(0)
        }
        WM_TRACKER_SHELL_CHANGE => {
            if wparam.0 != 0 {
                unsafe {
                    let mut ppidl: *mut *mut ITEMIDLIST = std::ptr::null_mut();
                    let mut event_id: i32 = 0;
                    let lock = SHChangeNotification_Lock(
                        HANDLE(wparam.0 as *mut c_void),
                        lparam.0 as u32,
                        Some(&mut ppidl),
                        Some(&mut event_id),
                    );
                    if !lock.is_invalid() {
                        let _ = SHChangeNotification_Unlock(lock);
                    }
                }
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                let fire_leading = {
                    let mut inner = state.inner.borrow_mut();
                    if !inner.shell_change_timer_armed {
                        inner.shell_change_timer_armed = true;
                        true
                    } else {
                        false
                    }
                };
                if fire_leading {
                    if let Some(ref cb) = state.on_shell_change {
                        invoke_tracker_callback(|| cb());
                    }
                    if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
                        || unsafe {
                            SetTimer(
                                Some(hwnd),
                                SHELL_CHANGE_TIMER_ID,
                                SHELL_CHANGE_COALESCE_MS,
                                None,
                            )
                        } == 0
                    {
                        state.inner.borrow_mut().shell_change_timer_armed = false;
                    }
                }
                if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                    unsafe {
                        let _ = SetTimer(
                            Some(hwnd),
                            SHELL_CHANGE_FOLLOWUP_TIMER_ID,
                            SHELL_CHANGE_FOLLOWUP_MS,
                            None,
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == LIFECYCLE_SETTLE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), LIFECYCLE_SETTLE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) }
                && needs_liveness_rescan(&state.snapshot)
            {
                recompute_snapshot(&state, true);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == SHELL_CHANGE_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), SHELL_CHANGE_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                state.inner.borrow_mut().shell_change_timer_armed = false;
                if let Some(ref cb) = state.on_shell_change {
                    invoke_tracker_callback(|| cb());
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == SHELL_CHANGE_FOLLOWUP_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), SHELL_CHANGE_FOLLOWUP_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) }
                && let Some(ref cb) = state.on_shell_change
            {
                invoke_tracker_callback(|| cb());
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == REFRESH_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), REFRESH_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_tracker_state(hwnd) } {
                state.inner.borrow_mut().timer_armed = false;
                recompute_snapshot(&state, true);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
