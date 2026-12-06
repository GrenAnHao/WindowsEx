use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_REORDER,
    EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, FindWindowExW, FindWindowW, GA_ROOT, GetAncestor,
    GetClassNameW, GetMessageW, GetShellWindow, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, KillTimer, MSG, OBJID_WINDOW, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
    SW_HIDE, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetTimer, SetWindowPos, ShowWindow, ShowWindowAsync, TranslateMessage,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_QUIT, WM_TIMER,
};
use windows::core::{PCWSTR, w};

use crate::{Result, ShellWin32Error};

use super::guard::find_all_tray_hwnds;
use super::workarea::{
    HID_SHELL_WINDOWS, backup_and_enable_native_taskbar_autohide, register_hidden_hwnd,
    restore_original_tray_state,
};

pub(super) static WORKAREA_EPOCH: AtomicU64 = AtomicU64::new(1);
const MAX_TRACKED_TRAYS: usize = 16;
pub(super) static TRACKED_TRAY_HWNDS: [AtomicIsize; MAX_TRACKED_TRAYS] =
    [const { AtomicIsize::new(0) }; MAX_TRACKED_TRAYS];
pub(super) static TRAY_GUARD_THREAD_ID: AtomicU32 = AtomicU32::new(0);
pub(super) static TRAY_GUARD_SKIP_OWN_PROCESS: AtomicBool = AtomicBool::new(true);
pub(super) static TRAY_GUARD_LOCATION_PID: AtomicU32 = AtomicU32::new(0);
static FOLLOWUP_TIMER_PENDING: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(super) static TRAY_WIN_EVENT_PROMOTE_CALLS: AtomicUsize = AtomicUsize::new(0);
static LAST_REHIDE_WARN_SECS: AtomicU64 = AtomicU64::new(0);
pub(super) static AUTOHIDE_SETTLED_FAST: AtomicBool = AtomicBool::new(true);
/// Depth of an active "native tray borrow": while `> 0` the keep-hidden guard must NOT re-hide
/// Explorer's taskbar, because the borrower deliberately shows it (transparently, alpha `0`) for
/// a few hundred milliseconds to drive its XAML tray through UIAutomation. See
/// [`with_native_tray_borrow`].
static NATIVE_TRAY_BORROWS: AtomicUsize = AtomicUsize::new(0);

/// `true` while a caller holds a native-tray borrow ([`with_native_tray_borrow`]).
#[inline]
pub(crate) fn is_native_tray_borrowed() -> bool {
    NATIVE_TRAY_BORROWS.load(Ordering::Acquire) != 0
}

/// Suspends the taskbar keep-hidden guard for the duration of `f`.
///
/// Inside the closure the caller may transiently show Explorer's `Shell_TrayWnd` (rendered fully
/// transparent) and its overflow flyout so their XAML `NotifyIconView` elements become reachable
/// through UIAutomation; every guard path (WinEvent hook, sweep, watchdog) skips re-hiding while
/// the borrow is held. When the last borrower releases, the native taskbars are hidden again
/// synchronously (if the guard is active), so a panic inside `f` can never leave them visible.
pub(crate) fn with_native_tray_borrow<R>(f: impl FnOnce() -> R) -> R {
    NATIVE_TRAY_BORROWS.fetch_add(1, Ordering::AcqRel);
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            if NATIVE_TRAY_BORROWS.fetch_sub(1, Ordering::AcqRel) == 1 {
                hide_native_trays_now();
            }
        }
    }
    let _release = Release;
    f()
}

/// Synchronously hides every native taskbar (`Shell_TrayWnd` / `Shell_SecondaryTrayWnd`) and the
/// NotifyIcon overflow flyout, regardless of any active borrow. No-op while the guard is inactive.
pub(crate) fn hide_native_trays_now() {
    if !HID_SHELL_WINDOWS.load(Ordering::Acquire) {
        return;
    }
    for raw in find_all_tray_hwnds() {
        let hwnd = HWND(raw as *mut c_void);
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
    unsafe {
        if let Ok(overflow) = FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), PCWSTR::null())
            && !overflow.0.is_null()
            && IsWindowVisible(overflow).as_bool()
        {
            let _ = ShowWindow(overflow, SW_HIDE);
        }
    }
    crate::tray::promote_active_tray_proxy_zorder();
}
static AUTOHIDE_SETTLE_SYNC: OnceLock<(Mutex<bool>, Condvar)> = OnceLock::new();

fn autohide_settle_sync() -> &'static (Mutex<bool>, Condvar) {
    AUTOHIDE_SETTLE_SYNC.get_or_init(|| (Mutex::new(true), Condvar::new()))
}

pub(super) fn mark_autohide_settled(settled: bool) {
    let pair = autohide_settle_sync();
    let mut guard = pair.0.lock().unwrap_or_else(|e| e.into_inner());
    *guard = settled;
    AUTOHIDE_SETTLED_FAST.store(settled, Ordering::Release);
    if settled {
        pair.1.notify_all();
    }
}

/// Waits (up to `timeout`, waking early on `stop_flag`) for `TaskbarKeepHiddenGuard`'s initial
/// `SHAppBarMessage(ABM_SETSTATE, ABS_AUTOHIDE)` to finish so `setup_monitor_workareas_once`
/// never races an in-flight Explorer `ABM_SETSTATE` recalculation.
pub(crate) fn wait_for_native_taskbar_autohide_settled(
    timeout: std::time::Duration,
    stop_flag: Option<&AtomicBool>,
) {
    if AUTOHIDE_SETTLED_FAST.load(Ordering::Acquire) {
        return;
    }
    let deadline = std::time::Instant::now() + timeout;
    let pair = autohide_settle_sync();
    let mut guard = pair.0.lock().unwrap_or_else(|e| e.into_inner());
    while !*guard {
        if stop_flag.is_some_and(|f| f.load(Ordering::Acquire)) {
            break;
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            break;
        }
        let slice = (deadline - now).min(std::time::Duration::from_millis(15));
        let (next_guard, _) = pair
            .1
            .wait_timeout(guard, slice)
            .unwrap_or_else(|e| e.into_inner());
        guard = next_guard;
    }
}

/// Returns the monotonic kernel `SPI_SETWORKAREA` mutation epoch (incremented each time a monitor
/// work area is rewritten).
#[inline]
pub fn workarea_epoch() -> u64 {
    WORKAREA_EPOCH.load(Ordering::Acquire)
}

fn log_rehide_throttled(reason: &str, raw_hwnd: isize) {
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let prev = LAST_REHIDE_WARN_SECS.load(Ordering::Acquire);
    if (prev == 0 || now_secs.saturating_sub(prev) >= 10)
        && LAST_REHIDE_WARN_SECS
            .compare_exchange(prev, now_secs, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    {
        crate::logger::log_warn(format!(
            "explorer_guard re-hid resurfaced native taskbar hwnd=0x{raw_hwnd:x} via {reason}"
        ));
    }
}

pub(super) fn record_tracked_tray_hwnd(raw: isize) {
    if raw == 0 {
        return;
    }
    for slot in &TRACKED_TRAY_HWNDS {
        let cur = slot.load(Ordering::Acquire);
        if cur == raw {
            return;
        }
        if cur == 0
            && slot
                .compare_exchange(0, raw, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            return;
        }
    }
}

pub(super) fn clear_tracked_tray_hwnds() {
    for slot in &TRACKED_TRAY_HWNDS {
        slot.store(0, Ordering::Release);
    }
    FOLLOWUP_TIMER_PENDING.store(false, Ordering::Release);
}

pub(super) fn is_tracked_tray_hwnd(raw: isize) -> bool {
    if raw == 0 {
        return false;
    }
    TRACKED_TRAY_HWNDS
        .iter()
        .any(|slot| slot.load(Ordering::Acquire) == raw)
}

#[inline]
pub(crate) fn is_own_process_hwnd(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid != 0 && pid == unsafe { GetCurrentProcessId() }
}

/// Returns `true` when `path` refers to Windows' `explorer.exe` shell binary.
pub(crate) fn is_explorer_exe_path(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"))
}

pub(super) fn is_explorer_exe_hwnd(hwnd: HWND) -> bool {
    if hwnd.0.is_null() || is_own_process_hwnd(hwnd) {
        return false;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return false;
    }
    crate::window_tracker::query_process_exe_and_aumid(pid)
        .0
        .as_deref()
        .is_some_and(is_explorer_exe_path)
}

/// Returns the Explorer PID owning Windows' desktop shell window (`GetShellWindow()`),
/// excluding our own process so tray discovery never accidentally targets proxy windows or
/// non-Explorer hosts.
pub fn shell_owner_pid() -> Option<u32> {
    let shell_hwnd = unsafe { GetShellWindow() };
    if shell_hwnd.0.is_null() || !unsafe { IsWindow(Some(shell_hwnd)) }.as_bool() {
        return None;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(shell_hwnd, Some(&mut pid));
    }
    if pid != 0 && pid != unsafe { GetCurrentProcessId() } {
        Some(pid)
    } else {
        None
    }
}

pub(super) fn is_valid_explorer_tray_hwnd(hwnd: HWND, expected_shell_pid: Option<u32>) -> bool {
    if hwnd.0.is_null() || is_own_process_hwnd(hwnd) {
        return false;
    }
    if let Some(shell_pid) = expected_shell_pid {
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        return pid == shell_pid;
    }
    true
}

/// Finds Windows Explorer's primary taskbar (`Shell_TrayWnd`), validating Explorer's
/// `GetShellWindow()` PID (with `explorer.exe` binary-name fallback when `GetShellWindow()` PID
/// temporarily diverges) and skipping any `Shell_TrayWnd` proxy window owned by us.
pub fn find_explorer_primary_tray_hwnd() -> Option<HWND> {
    let expected_pid = shell_owner_pid();
    let mut prev: Option<HWND> = None;
    let mut fallback: Option<HWND> = None;
    let mut guard_iters = 0usize;
    unsafe {
        while guard_iters < 64 {
            guard_iters += 1;
            let Ok(h) = FindWindowExW(None, prev, w!("Shell_TrayWnd"), PCWSTR::null()) else {
                break;
            };
            if h.0.is_null() {
                break;
            }
            if is_valid_explorer_tray_hwnd(h, expected_pid) {
                return Some(h);
            }
            if fallback.is_none() && expected_pid.is_some() && is_explorer_exe_hwnd(h) {
                fallback = Some(h);
            }
            prev = Some(h);
        }
    }
    fallback
}

#[inline]
pub(super) fn utf16_eq_ascii(units: &[u16], ascii: &str) -> bool {
    units.len() == ascii.len()
        && units
            .iter()
            .zip(ascii.bytes())
            .all(|(&u, b)| u == u16::from(b))
}

pub(super) fn is_tray_window_class(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let mut buf = [0u16; 32];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    if len == 0 {
        return false;
    }
    let slice = &buf[..len];
    utf16_eq_ascii(slice, "Shell_TrayWnd") || utf16_eq_ascii(slice, "Shell_SecondaryTrayWnd")
}

/// Hides an Explorer taskbar (`Shell_TrayWnd` or any `Shell_SecondaryTrayWnd`) while preserving
/// its shell Z-order band (`SWP_NOZORDER`) so `ExplorerGuard::restore` / `emergency_restore_all`
/// restore it 100% losslessly.
///
/// Always runs non-blocking `ShowWindowAsync(SW_HIDE)` + `SetWindowPos(SWP_HIDEWINDOW |
/// SWP_ASYNCWINDOWPOS)`; for cross-process Explorer trays that remain visible immediately after,
/// issues `ShowWindow(hwnd, SW_HIDE)` so Win11 secondary XAML taskbars clear `WS_VISIBLE` reliably.
pub(super) fn hide_tray_window_async(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let _ = ShowWindowAsync(hwnd, SW_HIDE);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_HIDEWINDOW
                | SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOZORDER
                | SWP_NOACTIVATE
                | SWP_ASYNCWINDOWPOS,
        );
        if !is_own_process_hwnd(hwnd) && IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// Verifies that an untracked top-level window is a genuine Windows Explorer taskbar
/// (`Shell_TrayWnd` or `Shell_SecondaryTrayWnd` owned by `shell_owner_pid()` or `explorer.exe`),
/// rejecting own-process proxy windows and third-party class-name spoofs.
pub(crate) fn is_discoverable_explorer_tray_hwnd(hwnd: HWND) -> bool {
    if !is_tray_window_class(hwnd) {
        return false;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 || pid == crate::window_tracker::current_process_id_cached() {
        return false;
    }
    if let Some(shell_pid) = shell_owner_pid()
        && pid == shell_pid
    {
        return true;
    }
    is_explorer_exe_hwnd(hwnd)
}

/// Fast root-window target resolution for [`tray_keep_hidden_win_event_proc`] after entry has
/// already verified `GetAncestor(hwnd, GA_ROOT) == hwnd` (zero redundant `GetAncestor` syscalls on
/// `CabinetWClass` `LOCATIONCHANGE` / `REORDER`).
#[inline]
pub(super) fn resolve_root_tray_target_hwnd(hwnd: HWND, event: u32) -> Option<HWND> {
    if hwnd.0.is_null() {
        return None;
    }
    if is_tracked_tray_hwnd(hwnd.0 as isize) {
        return Some(hwnd);
    }
    let allow_class_discovery =
        event != EVENT_OBJECT_LOCATIONCHANGE && event != EVENT_OBJECT_REORDER;
    (allow_class_discovery && is_discoverable_explorer_tray_hwnd(hwnd)).then_some(hwnd)
}

/// Resolves a WinEvent target `hwnd` to its owning tracked or Explorer taskbar root window.
#[cfg(test)]
pub(super) fn resolve_tray_target_hwnd(hwnd: HWND, event: u32) -> Option<HWND> {
    if let Some(direct) = resolve_root_tray_target_hwnd(hwnd, event) {
        return Some(direct);
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    if !root.0.is_null() && root != hwnd {
        return resolve_root_tray_target_hwnd(root, event);
    }
    None
}

fn schedule_tray_guard_followup() {
    let guard_tid = TRAY_GUARD_THREAD_ID.load(Ordering::Acquire);
    if guard_tid == 0 {
        return;
    }
    if FOLLOWUP_TIMER_PENDING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
        && unsafe {
            PostThreadMessageW(
                guard_tid,
                WM_TRAY_GUARD_SCHEDULE_FOLLOWUP,
                WPARAM(0),
                LPARAM(0),
            )
        }
        .is_err()
    {
        FOLLOWUP_TIMER_PENDING.store(false, Ordering::Release);
    }
}

/// Immediately re-hides any visible native Windows taskbar (`Shell_TrayWnd` or
/// `Shell_SecondaryTrayWnd`) while [`ExplorerGuard`] is actively suppressing the native taskbar.
/// Uses non-blocking `ShowWindowAsync(SW_HIDE)` + `SetWindowPos(SWP_HIDEWINDOW | SWP_ASYNCWINDOWPOS)`.
pub(crate) fn rehide_visible_taskbars() {
    if !HID_SHELL_WINDOWS.load(Ordering::Acquire) || is_native_tray_borrowed() {
        return;
    }
    let mut rehid_any = false;
    for raw in find_all_tray_hwnds() {
        record_tracked_tray_hwnd(raw);
        register_hidden_hwnd(raw);
        let hwnd = HWND(raw as *mut c_void);
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool() {
                hide_tray_window_async(hwnd);
                log_rehide_throttled("sweep", raw);
                rehid_any = true;
            }
        }
    }
    // Also check any already-tracked HWNDs (including test dummy windows or newly spawned trays).
    for slot in &TRACKED_TRAY_HWNDS {
        let raw = slot.load(Ordering::Acquire);
        if raw == 0 {
            continue;
        }
        let hwnd = HWND(raw as *mut c_void);
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool() {
                hide_tray_window_async(hwnd);
                rehid_any = true;
            }
        }
    }
    if rehid_any {
        schedule_tray_guard_followup();
    }
    crate::tray::promote_active_tray_proxy_zorder();
}

/// Ultra-lightweight safety-net check invoked by `TaskbarKeepHiddenGuard`'s steady-state 1000 ms
/// timer and 120 ms post-event follow-up.
///
/// When native taskbars remain hidden (99.99% of ticks), performs ONLY `IsWindow` +
/// `IsWindowVisible` on the 1–2 cached `TRACKED_TRAY_HWNDS` slots (zero handle allocations, zero
/// disk I/O, zero memory allocations, zero `FindWindowExW`, zero Rune UI wakeups). Falls back to
/// `rehide_visible_taskbars()` only if all cached handles became invalid (e.g. Explorer restart).
pub(super) fn verify_tracked_taskbars_hidden_fast(allow_rediscover: bool) {
    if !HID_SHELL_WINDOWS.load(Ordering::Acquire) || is_native_tray_borrowed() {
        return;
    }
    let mut live_tracked = 0usize;
    let mut rehid_any = false;
    for slot in &TRACKED_TRAY_HWNDS {
        let raw = slot.load(Ordering::Acquire);
        if raw == 0 {
            continue;
        }
        let hwnd = HWND(raw as *mut c_void);
        if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
            let _ = slot.compare_exchange(raw, 0, Ordering::AcqRel, Ordering::Acquire);
            continue;
        }
        live_tracked += 1;
        if unsafe { IsWindowVisible(hwnd).as_bool() } {
            hide_tray_window_async(hwnd);
            log_rehide_throttled("watchdog", raw);
            rehid_any = true;
        }
    }
    if allow_rediscover {
        // Also discover any secondary monitor `Shell_SecondaryTrayWnd` (2nd, 3rd, ...) that
        // Explorer created or remapped after startup so it can never linger visible on screen.
        if live_tracked == 0 {
            rehide_visible_taskbars();
            return;
        }
        for raw in find_all_tray_hwnds() {
            if !is_tracked_tray_hwnd(raw) {
                record_tracked_tray_hwnd(raw);
                register_hidden_hwnd(raw);
            }
            let hwnd = HWND(raw as *mut c_void);
            if unsafe { IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool() } {
                hide_tray_window_async(hwnd);
                log_rehide_throttled("watchdog_rediscover", raw);
                rehid_any = true;
            }
        }
    }
    if rehid_any {
        crate::tray::promote_active_tray_proxy_zorder();
    }
}

const TRAY_SETTLE_DELAYS_MS: [u32; 4] = [150, 500, 1500, 3500];
const TRAY_FOLLOWUP_DELAY_MS: u32 = 120;
const WM_TRAY_GUARD_REBIND_EXPLORER: u32 = WM_APP + 0x201;
const WM_TRAY_GUARD_SCHEDULE_FOLLOWUP: u32 = WM_APP + 0x202;

pub(super) unsafe extern "system" fn tray_keep_hidden_win_event_proc(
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
    if !HID_SHELL_WINDOWS.load(Ordering::Acquire) || is_native_tray_borrowed() {
        return;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let current_pid = crate::window_tracker::current_process_id_cached();
    if pid == 0 || (TRAY_GUARD_SKIP_OWN_PROCESS.load(Ordering::Acquire) && pid == current_pid) {
        return;
    }
    if unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
        return;
    }
    let Some(target) = resolve_root_tray_target_hwnd(hwnd, event) else {
        return;
    };
    let raw = target.0 as isize;
    let was_tracked = is_tracked_tray_hwnd(raw);
    let is_visible = unsafe { IsWindowVisible(target).as_bool() };
    if !was_tracked {
        record_tracked_tray_hwnd(raw);
        register_hidden_hwnd(raw);
    }
    if event != EVENT_OBJECT_LOCATIONCHANGE && event != EVENT_OBJECT_REORDER {
        let guard_tid = TRAY_GUARD_THREAD_ID.load(Ordering::Acquire);
        if guard_tid != 0
            && pid != current_pid
            && pid != TRAY_GUARD_LOCATION_PID.load(Ordering::Acquire)
        {
            unsafe {
                let _ = PostThreadMessageW(
                    guard_tid,
                    WM_TRAY_GUARD_REBIND_EXPLORER,
                    WPARAM(pid as usize),
                    LPARAM(0),
                );
            }
        }
    }
    if !is_visible {
        return;
    }
    hide_tray_window_async(target);
    log_rehide_throttled("win_event", raw);
    schedule_tray_guard_followup();
    #[cfg(test)]
    {
        TRAY_WIN_EVENT_PROMOTE_CALLS.fetch_add(1, Ordering::AcqRel);
    }
    crate::tray::promote_active_tray_proxy_zorder();
}

pub(super) struct TaskbarKeepHiddenGuard {
    thread_id: Arc<AtomicU32>,
    stop_flag: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl TaskbarKeepHiddenGuard {
    /// Starts the taskbar keep-hidden guard thread asynchronously without blocking the caller
    /// (safe to invoke from Dock's Frame-0 `on_frame_drawn` callback with `< 0.5 ms` overhead).
    ///
    /// When `enable_autohide` is `true`, the background thread backs up and switches Explorer's
    /// native taskbar to `ABS_AUTOHIDE` after installing its WinEvent hooks, re-hides any
    /// resurfaced taskbar, and requests any active `MenuBarAppBar` to re-align `rcWork.bottom`.
    pub(super) fn start_async(enable_autohide: bool) -> Result<Self> {
        Self::start_impl(true, true, enable_autohide, false)
    }

    #[cfg(test)]
    pub(super) fn start_internal(skip_own_process: bool, run_startup_settle_timers: bool) -> Result<Self> {
        Self::start_impl(skip_own_process, run_startup_settle_timers, false, true)
    }

    #[allow(clippy::too_many_lines)]
    fn start_impl(
        skip_own_process: bool,
        run_startup_settle_timers: bool,
        enable_autohide: bool,
        wait_for_ready: bool,
    ) -> Result<Self> {
        let ready_chan = wait_for_ready.then(|| mpsc::sync_channel::<Result<u32>>(1));
        let (tx, rx) = match ready_chan {
            Some((t, r)) => (Some(t), Some(r)),
            None => (None, None),
        };
        let thread_id = Arc::new(AtomicU32::new(0));
        let tid_clone = Arc::clone(&thread_id);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        if enable_autohide {
            mark_autohide_settled(false);
        }

        struct AutohideSettleGuard(bool);
        impl AutohideSettleGuard {
            fn finish(&mut self) {
                if self.0 {
                    self.0 = false;
                    mark_autohide_settled(true);
                }
            }
        }
        impl Drop for AutohideSettleGuard {
            fn drop(&mut self) {
                self.finish();
            }
        }

        struct TrayGuardGlobalsCleanup {
            tid: u32,
        }
        impl Drop for TrayGuardGlobalsCleanup {
            fn drop(&mut self) {
                FOLLOWUP_TIMER_PENDING.store(false, Ordering::Release);
                TRAY_GUARD_LOCATION_PID.store(0, Ordering::Release);
                TRAY_GUARD_SKIP_OWN_PROCESS.store(true, Ordering::Release);
                let _ = TRAY_GUARD_THREAD_ID.compare_exchange(
                    self.tid,
                    0,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            }
        }

        let join_handle = thread::Builder::new()
            .name("shell-win32-tray-guard".into())
            .spawn(move || {
                let mut autohide_guard = AutohideSettleGuard(enable_autohide);
                let tid = unsafe { GetCurrentThreadId() };
                let mut msg = MSG::default();
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                }
                TRAY_GUARD_SKIP_OWN_PROCESS.store(skip_own_process, Ordering::Release);
                tid_clone.store(tid, Ordering::Release);
                TRAY_GUARD_THREAD_ID.store(tid, Ordering::Release);
                let _globals_cleanup = TrayGuardGlobalsCleanup { tid };

                if stop_clone.load(Ordering::Acquire) || !HID_SHELL_WINDOWS.load(Ordering::Acquire) {
                    if let Some(ref sender) = tx {
                        let _ = sender.send(Ok(tid));
                    }
                    return;
                }

                let flags = if skip_own_process {
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS
                } else {
                    WINEVENT_OUTOFCONTEXT
                };

                // Keep `EVENT_OBJECT_SHOW` / `EVENT_OBJECT_UNCLOAKED` global (low frequency, catches
                // Explorer restarts creating fresh `Shell_TrayWnd` handles), but scope high-volume
                // `EVENT_OBJECT_LOCATIONCHANGE` and `EVENT_OBJECT_REORDER` strictly to Explorer's
                // PID in production so unrelated apps never wake `shell-win32-tray-guard`.
                let hook_show = unsafe {
                    SetWinEventHook(
                        EVENT_OBJECT_SHOW,
                        EVENT_OBJECT_SHOW,
                        None,
                        Some(tray_keep_hidden_win_event_proc),
                        0,
                        0,
                        flags,
                    )
                };
                let hook_uncloaked = unsafe {
                    SetWinEventHook(
                        EVENT_OBJECT_UNCLOAKED,
                        EVENT_OBJECT_UNCLOAKED,
                        None,
                        Some(tray_keep_hidden_win_event_proc),
                        0,
                        0,
                        flags,
                    )
                };
                let mut location_pid = if skip_own_process {
                    shell_owner_pid()
                        .or_else(|| {
                            find_explorer_primary_tray_hwnd().and_then(|h| {
                                let mut pid = 0u32;
                                unsafe {
                                    let _ = GetWindowThreadProcessId(h, Some(&mut pid));
                                }
                                (pid != 0).then_some(pid)
                            })
                        })
                        .unwrap_or(0)
                } else {
                    unsafe { GetCurrentProcessId() }
                };
                TRAY_GUARD_LOCATION_PID.store(location_pid, Ordering::Release);
                let mut hook_location = if location_pid != 0 {
                    unsafe {
                        SetWinEventHook(
                            EVENT_OBJECT_LOCATIONCHANGE,
                            EVENT_OBJECT_LOCATIONCHANGE,
                            None,
                            Some(tray_keep_hidden_win_event_proc),
                            location_pid,
                            0,
                            flags,
                        )
                    }
                } else {
                    HWINEVENTHOOK::default()
                };
                let mut hook_reorder = if location_pid != 0 {
                    unsafe {
                        SetWinEventHook(
                            EVENT_OBJECT_REORDER,
                            EVENT_OBJECT_REORDER,
                            None,
                            Some(tray_keep_hidden_win_event_proc),
                            location_pid,
                            0,
                            flags,
                        )
                    }
                } else {
                    HWINEVENTHOOK::default()
                };

                let mut settle_idx = 0usize;
                let mut active_timer_id: usize = if run_startup_settle_timers {
                    let delay = TRAY_SETTLE_DELAYS_MS[settle_idx];
                    settle_idx += 1;
                    unsafe { SetTimer(None, 0, delay, None) }
                } else {
                    0
                };
                let mut followup_timer_id: usize = 0;

                if let Some(sender) = tx {
                    let _ = sender.send(Ok(tid));
                }

                // Perform blocking Explorer `SHAppBarMessage(ABM_SETSTATE, ABS_AUTOHIDE)` on this
                // dedicated background guard thread so Dock Frame 0 / UI thread NEVER stalls.
                if enable_autohide
                    && !stop_clone.load(Ordering::Acquire)
                    && HID_SHELL_WINDOWS.load(Ordering::Acquire)
                {
                    backup_and_enable_native_taskbar_autohide();
                    if stop_clone.load(Ordering::Acquire)
                        || !HID_SHELL_WINDOWS.load(Ordering::Acquire)
                    {
                        restore_original_tray_state();
                        unsafe {
                            if active_timer_id != 0 {
                                let _ = KillTimer(None, active_timer_id);
                            }
                            for hook in [hook_show, hook_uncloaked, hook_location, hook_reorder] {
                                if !hook.is_invalid() {
                                    let _ = UnhookWinEvent(hook);
                                }
                            }
                        }
                        return;
                    }
                    rehide_visible_taskbars();
                }
                autohide_guard.finish();

                unsafe {
                    while !stop_clone.load(Ordering::Acquire)
                        && GetMessageW(&mut msg, None, 0, 0).as_bool()
                    {
                        if msg.message == WM_TRAY_GUARD_REBIND_EXPLORER && skip_own_process {
                            let new_pid = msg.wParam.0 as u32;
                            if new_pid != 0 && new_pid != location_pid {
                                if !hook_location.is_invalid() {
                                    let _ = UnhookWinEvent(hook_location);
                                }
                                if !hook_reorder.is_invalid() {
                                    let _ = UnhookWinEvent(hook_reorder);
                                }
                                location_pid = new_pid;
                                TRAY_GUARD_LOCATION_PID.store(location_pid, Ordering::Release);
                                hook_location = SetWinEventHook(
                                    EVENT_OBJECT_LOCATIONCHANGE,
                                    EVENT_OBJECT_LOCATIONCHANGE,
                                    None,
                                    Some(tray_keep_hidden_win_event_proc),
                                    location_pid,
                                    0,
                                    flags,
                                );
                                hook_reorder = SetWinEventHook(
                                    EVENT_OBJECT_REORDER,
                                    EVENT_OBJECT_REORDER,
                                    None,
                                    Some(tray_keep_hidden_win_event_proc),
                                    location_pid,
                                    0,
                                    flags,
                                );
                            }
                            continue;
                        }
                        if msg.message == WM_TRAY_GUARD_SCHEDULE_FOLLOWUP {
                            FOLLOWUP_TIMER_PENDING.store(false, Ordering::Release);
                            if followup_timer_id != 0 {
                                let _ = KillTimer(None, followup_timer_id);
                            }
                            followup_timer_id = SetTimer(None, 0, TRAY_FOLLOWUP_DELAY_MS, None);
                            continue;
                        }
                        if msg.message == WM_TIMER {
                            if followup_timer_id != 0 && msg.wParam.0 == followup_timer_id {
                                let _ = KillTimer(None, followup_timer_id);
                                followup_timer_id = 0;
                                verify_tracked_taskbars_hidden_fast(run_startup_settle_timers);
                                continue;
                            }
                            if active_timer_id != 0 && msg.wParam.0 == active_timer_id {
                                let _ = KillTimer(None, active_timer_id);
                                active_timer_id = 0;
                                rehide_visible_taskbars();
                                if settle_idx < TRAY_SETTLE_DELAYS_MS.len() {
                                    let delay = TRAY_SETTLE_DELAYS_MS[settle_idx];
                                    settle_idx += 1;
                                    active_timer_id = SetTimer(None, 0, delay, None);
                                }
                                continue;
                            }
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    if active_timer_id != 0 {
                        let _ = KillTimer(None, active_timer_id);
                    }
                    if followup_timer_id != 0 {
                        let _ = KillTimer(None, followup_timer_id);
                    }
                    for hook in [hook_show, hook_uncloaked, hook_location, hook_reorder] {
                        if !hook.is_invalid() {
                            let _ = UnhookWinEvent(hook);
                        }
                    }
                }
            })
            .map_err(|e| {
                if enable_autohide {
                    mark_autohide_settled(true);
                }
                ShellWin32Error::InvalidState(format!("spawn shell-win32-tray-guard: {e}"))
            })?;

        if let Some(rx) = rx {
            match rx.recv() {
                Ok(Ok(_tid)) => Ok(Self {
                    thread_id,
                    stop_flag,
                    join_handle: Some(join_handle),
                }),
                Ok(Err(err)) => {
                    let _ = join_handle.join();
                    Err(err)
                }
                Err(_) => {
                    let _ = join_handle.join();
                    Err(ShellWin32Error::InvalidState(
                        "tray guard thread terminated during startup".into(),
                    ))
                }
            }
        } else {
            Ok(Self {
                thread_id,
                stop_flag,
                join_handle: Some(join_handle),
            })
        }
    }

    pub(super) fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        let mut tid = self.thread_id.load(Ordering::Acquire);
        if tid == 0
            && let Some(ref handle) = self.join_handle
        {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
            while !handle.is_finished() && std::time::Instant::now() < deadline {
                tid = self.thread_id.load(Ordering::Acquire);
                if tid != 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            self.thread_id.store(0, Ordering::Release);
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for TaskbarKeepHiddenGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

