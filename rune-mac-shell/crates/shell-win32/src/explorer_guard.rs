//! Safety Guard #1 (`ExplorerGuard`): safely hides Windows Explorer taskbar and
//! optional desktop icon list without EVER terminating `explorer.exe`, and guarantees
//! idempotent restoration on drop, panic, console Ctrl+C/close/logoff/shutdown, and
//! global `Ctrl + Alt + Shift + Q` escape hotkey.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, Once, OnceLock, mpsc};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, POINT, RECT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateDIBSection,
    DIB_RGB_COLORS, EnumDisplayMonitors, GdiFlush, GetMonitorInfoW, HALFTONE, HDC, HGDIOBJ,
    HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow, SRCCOPY, SetStretchBltMode, StretchBlt,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
    SetConsoleCtrlHandler,
};
use windows::Win32::System::Memory::{
    SETPROCESSWORKINGSETSIZEEX_FLAGS, SetProcessWorkingSetSizeEx,
};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
    INFINITE, OpenEventW, ResetEvent, SetEvent, WaitForMultipleObjects,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_REMOVE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_REORDER,
    EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EnumWindows, FindWindowExW, FindWindowW, GA_ROOT,
    GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClassNameW, GetMessageW, GetShellWindow,
    GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId, HWND_BROADCAST,
    IsIconic, IsWindow, IsWindowVisible, IsZoomed, KillTimer, MSG, OBJID_WINDOW, PM_NOREMOVE,
    PeekMessageW, PostThreadMessageW, SMTO_ABORTIFHUNG, SMTO_NOTIMEOUTIFNOTHUNG,
    SPI_GETDESKWALLPAPER, SPI_GETWORKAREA, SPI_SETWORKAREA, SW_HIDE, SW_SHOW, SWP_ASYNCWINDOWPOS,
    SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW, SendNotifyMessageW,
    SetTimer, SetWindowPlacement, SetWindowPos, ShowWindow, ShowWindowAsync, SystemParametersInfoW,
    TranslateMessage, WINDOWPLACEMENT, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP,
    WM_HOTKEY, WM_QUIT, WM_SETTINGCHANGE, WM_TIMER, WS_CAPTION, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::raii::{
    OwnedCompatDc, OwnedHBitmap, OwnedHandle, OwnedScreenDc, SelectedGdiObject,
};
use crate::{Result, ShellWin32Error, utf16_slice_to_string};

/// Default hotkey ID for `Ctrl + Alt + Shift + Q`.
pub const ESCAPE_HOTKEY_ID: i32 = 0x5151;
/// Virtual-key code `'Q'` for the global escape hotkey.
pub const ESCAPE_HOTKEY_VK: u32 = b'Q' as u32;
/// Default hotkey ID for the Spotlight launcher (`Alt + Space` / `--launcher-hotkey`).
pub const SPOTLIGHT_HOTKEY_ID: i32 = 0x5152;
/// Virtual-key code `VK_SPACE` (`0x20`).
pub const SPOTLIGHT_DEFAULT_VK: u32 = 0x20;

#[derive(Default)]
struct RestoreRegistry {
    hidden_hwnds: Vec<isize>,
    registered_appbars: Vec<isize>,
    original_workarea: Option<RECT>,
    original_monitor_workareas: HashMap<isize, RECT>,
    original_monitor_rects: HashMap<isize, RECT>,
    workarea_modified: bool,
    original_tray_state: Option<usize>,
    tray_state_modified: bool,
}

static RESTORE_REGISTRY: OnceLock<Mutex<RestoreRegistry>> = OnceLock::new();
static HOOKS_INSTALLED: Once = Once::new();
static HID_SHELL_WINDOWS: AtomicBool = AtomicBool::new(false);
static WORKAREA_UPDATE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
static WORKAREA_EPOCH: AtomicU64 = AtomicU64::new(1);
const MAX_TRACKED_TRAYS: usize = 16;
static TRACKED_TRAY_HWNDS: [AtomicIsize; MAX_TRACKED_TRAYS] =
    [const { AtomicIsize::new(0) }; MAX_TRACKED_TRAYS];
static TRAY_GUARD_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static TRAY_GUARD_SKIP_OWN_PROCESS: AtomicBool = AtomicBool::new(true);
static TRAY_GUARD_LOCATION_PID: AtomicU32 = AtomicU32::new(0);
static FOLLOWUP_TIMER_PENDING: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static TRAY_WIN_EVENT_PROMOTE_CALLS: AtomicUsize = AtomicUsize::new(0);
static LAST_REHIDE_WARN_SECS: AtomicU64 = AtomicU64::new(0);
static AUTOHIDE_SETTLED_FAST: AtomicBool = AtomicBool::new(true);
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

fn mark_autohide_settled(settled: bool) {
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

fn record_tracked_tray_hwnd(raw: isize) {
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

fn clear_tracked_tray_hwnds() {
    for slot in &TRACKED_TRAY_HWNDS {
        slot.store(0, Ordering::Release);
    }
    FOLLOWUP_TIMER_PENDING.store(false, Ordering::Release);
}

fn is_tracked_tray_hwnd(raw: isize) -> bool {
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

fn is_explorer_exe_hwnd(hwnd: HWND) -> bool {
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

fn is_valid_explorer_tray_hwnd(hwnd: HWND, expected_shell_pid: Option<u32>) -> bool {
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
fn utf16_eq_ascii(units: &[u16], ascii: &str) -> bool {
    units.len() == ascii.len()
        && units
            .iter()
            .zip(ascii.bytes())
            .all(|(&u, b)| u == u16::from(b))
}

fn is_tray_window_class(hwnd: HWND) -> bool {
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
fn hide_tray_window_async(hwnd: HWND) {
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
fn resolve_root_tray_target_hwnd(hwnd: HWND, event: u32) -> Option<HWND> {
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
fn resolve_tray_target_hwnd(hwnd: HWND, event: u32) -> Option<HWND> {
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
fn verify_tracked_taskbars_hidden_fast(allow_rediscover: bool) {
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

unsafe extern "system" fn tray_keep_hidden_win_event_proc(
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

struct TaskbarKeepHiddenGuard {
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
    fn start_async(enable_autohide: bool) -> Result<Self> {
        Self::start_impl(true, true, enable_autohide, false)
    }

    #[cfg(test)]
    fn start_internal(skip_own_process: bool, run_startup_settle_timers: bool) -> Result<Self> {
        Self::start_impl(skip_own_process, run_startup_settle_timers, false, true)
    }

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

    fn stop(&mut self) {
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

struct WorkAreaReentrancyGuard;

impl WorkAreaReentrancyGuard {
    fn try_enter() -> Option<Self> {
        (!WORKAREA_UPDATE_IN_PROGRESS.swap(true, Ordering::AcqRel)).then_some(Self)
    }
}

impl Drop for WorkAreaReentrancyGuard {
    fn drop(&mut self) {
        WORKAREA_UPDATE_IN_PROGRESS.store(false, Ordering::Release);
    }
}

/// Returns `true` while `enforce_primary_workarea` is actively calling `SPI_SETWORKAREA` so
/// re-entrant `WM_SETTINGCHANGE` callbacks cannot trigger a self-excitation loop.
pub fn is_workarea_update_in_progress() -> bool {
    WORKAREA_UPDATE_IN_PROGRESS.load(Ordering::Acquire)
}

fn registry() -> &'static Mutex<RestoreRegistry> {
    RESTORE_REGISTRY.get_or_init(|| Mutex::new(RestoreRegistry::default()))
}

fn push_unique(vec: &mut Vec<isize>, hwnd: isize) {
    if hwnd != 0 && !vec.contains(&hwnd) {
        vec.push(hwnd);
    }
}

/// Returns `true` if `ExplorerGuard` currently has native taskbar windows (`Shell_TrayWnd`) hidden.
pub(crate) fn are_shell_taskbars_hidden() -> bool {
    HID_SHELL_WINDOWS.load(Ordering::Acquire)
}

/// Queries the current live primary monitor work area via `SystemParametersInfoW(SPI_GETWORKAREA)`.
pub fn query_primary_workarea() -> Option<RECT> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let mut rc = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rc as *mut RECT as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if ok && rc.right > rc.left && rc.bottom > rc.top {
        Some(rc)
    } else {
        None
    }
}

/// Enumerates live `(hmonitor, rc_monitor, rc_work, is_primary)` across all physical displays.
pub fn query_all_monitor_workareas() -> Vec<(isize, RECT, RECT, bool)> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    unsafe extern "system" fn enum_wa_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _clip: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        if hmon.is_invalid() || lparam.0 == 0 {
            return BOOL(1);
        }
        let out = unsafe { &mut *(lparam.0 as *mut Vec<(isize, RECT, RECT, bool)>) };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hmon, &mut mi).as_bool() } {
            let is_primary = (mi.dwFlags & 1) != 0;
            out.push((hmon.0 as isize, mi.rcMonitor, mi.rcWork, is_primary));
        }
        BOOL(1)
    }

    let mut out = Vec::with_capacity(4);
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_wa_proc),
            LPARAM(&mut out as *mut Vec<(isize, RECT, RECT, bool)> as isize),
        );
    }
    out
}

/// Queries live `rcWork` for a specific `hmonitor` (`MONITORINFO::rcWork`).
pub fn query_monitor_workarea(hmonitor: isize) -> Option<RECT> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    if hmonitor == 0 {
        return None;
    }
    let hmon = HMONITOR(hmonitor as *mut c_void);
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut mi).as_bool() }
        && mi.rcWork.right > mi.rcWork.left
        && mi.rcWork.bottom > mi.rcWork.top
    {
        Some(mi.rcWork)
    } else {
        None
    }
}

/// Captures the original primary monitor `SPI_GETWORKAREA` rectangle and all currently attached
/// monitor `rcWork` rectangles once before any shell taskbar hiding or AppBar modifications occur.
pub fn capture_original_workarea_once() -> Option<RECT> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let all_monitors = query_all_monitor_workareas();
    let live_primary = query_primary_workarea();
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    for (hmon, mon_rc, work, _) in all_monitors {
        if work.right > work.left && work.bottom > work.top {
            reg.original_monitor_workareas.entry(hmon).or_insert(work);
            reg.original_monitor_rects.entry(hmon).or_insert(mon_rc);
        }
    }
    if let Some(existing) = reg.original_workarea {
        return Some(existing);
    }
    if let Some(rc) = live_primary {
        reg.original_workarea = Some(rc);
        Some(rc)
    } else {
        None
    }
}

/// Marks system work areas as modified so `restore_original_workarea` and `emergency_restore_all`
/// ALWAYS restore every display's original `rcWork` (even if `ABM_SETPOS` ran before
/// `SPI_SETWORKAREA`).
pub(crate) fn mark_workarea_modified() {
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    reg.workarea_modified = true;
}

/// Refreshes saved baseline monitor work areas on `WM_DISPLAYCHANGE` so mid-session
/// monitor resolution or hot-plug changes never restore stale coordinates on exit,
/// while preserving untouched monitors' original pre-shell `rcWork`.
pub(crate) fn refresh_original_workarea_for_display_change(work_rect: RECT) {
    if work_rect.right <= work_rect.left || work_rect.bottom <= work_rect.top {
        return;
    }
    let all_monitors = query_all_monitor_workareas();
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    let mut active_set = Vec::with_capacity(all_monitors.len());
    for (hmon, mon_rc, live_work, is_primary) in all_monitors {
        active_set.push(hmon);
        let unchanged_mon = reg.original_monitor_rects.get(&hmon).copied() == Some(mon_rc);
        if unchanged_mon
            && let Some(prev_work) = reg.original_monitor_workareas.get(&hmon).copied()
            && prev_work.left >= mon_rc.left
            && prev_work.top >= mon_rc.top
            && prev_work.right <= mon_rc.right
            && prev_work.bottom <= mon_rc.bottom
        {
            if is_primary {
                reg.original_workarea = Some(prev_work);
            }
            continue;
        }
        reg.original_monitor_rects.insert(hmon, mon_rc);
        if is_primary {
            reg.original_workarea = Some(work_rect);
            reg.original_monitor_workareas.insert(hmon, work_rect);
        } else {
            let bottom = query_visible_bottom_taskbar_top_on_monitor(&mon_rc)
                .unwrap_or(mon_rc.bottom);
            let baseline = RECT {
                left: mon_rc.left,
                top: mon_rc.top,
                right: mon_rc.right,
                bottom: bottom.max(mon_rc.top + 1),
            };
            if live_work.right > live_work.left && live_work.bottom > live_work.top {
                reg.original_monitor_workareas.insert(hmon, baseline);
            }
        }
    }
    reg.original_monitor_workareas
        .retain(|hmon, _| active_set.contains(hmon));
    reg.original_monitor_rects
        .retain(|hmon, _| active_set.contains(hmon));
}

fn query_visible_bottom_taskbar_top_on_monitor(mon_rc: &RECT) -> Option<i32> {
    if are_shell_taskbars_hidden() {
        return None;
    }
    let mon_mid_y = mon_rc.top + (mon_rc.bottom - mon_rc.top) / 2;
    for raw in find_all_tray_hwnds() {
        let hwnd = HWND(raw as *mut c_void);
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            continue;
        }
        let mut tray_rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut tray_rc) }.is_err() {
            continue;
        }
        if tray_rc.top > mon_mid_y
            && tray_rc.top < mon_rc.bottom
            && tray_rc.bottom >= mon_rc.bottom - 4
            && tray_rc.right > mon_rc.left
            && tray_rc.left < mon_rc.right
        {
            return Some(tray_rc.top);
        }
    }
    None
}

/// Maximum per-window timeout (ms) for asynchronous `HWND_BROADCAST` `WM_SETTINGCHANGE`
/// notifications dispatched off the UI thread (replaces synchronous 5,000 ms `SPIF_SENDCHANGE`).
#[allow(dead_code)]
pub(crate) const SETTING_CHANGE_BROADCAST_TIMEOUT_MS: u32 = 80;

#[allow(dead_code)]
struct SettingChangeBroadcastQueue {
    pending: Vec<u32>,
    in_flight: bool,
}

#[allow(dead_code)]
static SETTING_CHANGE_BROADCASTER: OnceLock<Mutex<SettingChangeBroadcastQueue>> = OnceLock::new();

#[allow(dead_code)]
fn setting_change_queue() -> &'static Mutex<SettingChangeBroadcastQueue> {
    SETTING_CHANGE_BROADCASTER.get_or_init(|| {
        Mutex::new(SettingChangeBroadcastQueue {
            pending: Vec::with_capacity(4),
            in_flight: false,
        })
    })
}

const MAX_EXTRA_EMERGENCY_RESTORE_HOOKS: usize = 16;
static EXTRA_EMERGENCY_RESTORE_HOOKS: [AtomicUsize; MAX_EXTRA_EMERGENCY_RESTORE_HOOKS] =
    [const { AtomicUsize::new(0) }; MAX_EXTRA_EMERGENCY_RESTORE_HOOKS];
static EXTRA_RESTORE_ACTIVE_TID: AtomicU32 = AtomicU32::new(0);

/// Registers an idempotent process-global restoration hook invoked by [`emergency_restore_all`].
///
/// Used by higher-level crates such as `shell-app`'s WPN native toast suppression
/// (`os_services::wpn::suppress::restore_from_backup`) so all four fail-safe restoration paths
/// (panic hook, console Ctrl+C/close/logoff/shutdown handler, RAII drop, and `Ctrl+Alt+Shift+Q`)
/// unconditionally restore external OS state.
///
/// Note: `shell-launcher` (planned under `replace-explorer-shell`, currently frozen) will also
/// invoke this restoration path / WPN backup restoration before falling back to `explorer.exe`.
///
/// Lock-free and deduplicated by function pointer address. Returns `true` if registered (newly
/// inserted or already present), or `false` if the hook table is full.
pub fn register_extra_emergency_restore_hook(hook: fn()) -> bool {
    let addr = hook as usize;
    if addr == 0 {
        return false;
    }
    for slot in &EXTRA_EMERGENCY_RESTORE_HOOKS {
        let cur = slot.load(Ordering::Acquire);
        if cur == addr {
            return true;
        }
        if cur == 0
            && slot
                .compare_exchange(0, addr, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            return true;
        }
        if slot.load(Ordering::Acquire) == addr {
            return true;
        }
    }
    false
}

fn run_extra_emergency_restore_hooks() {
    let tid = unsafe { GetCurrentThreadId() };
    if tid != 0 && EXTRA_RESTORE_ACTIVE_TID.load(Ordering::Acquire) == tid {
        return;
    }
    let claimed_tid = tid != 0
        && EXTRA_RESTORE_ACTIVE_TID
            .compare_exchange(0, tid, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
    struct TidReset(bool, u32);
    impl Drop for TidReset {
        fn drop(&mut self) {
            if self.0 {
                let _ = EXTRA_RESTORE_ACTIVE_TID.compare_exchange(
                    self.1,
                    0,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            }
        }
    }
    let _reset = TidReset(claimed_tid, tid);

    for slot in &EXTRA_EMERGENCY_RESTORE_HOOKS {
        let addr = slot.load(Ordering::Acquire);
        if addr == 0 {
            continue;
        }
        // SAFETY: Every non-zero slot value was stored by `register_extra_emergency_restore_hook`
        // from a valid `fn()` pointer.
        let hook: fn() = unsafe { std::mem::transmute::<usize, fn()>(addr) };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(hook));
    }
}

/// Dispatches `WM_SETTINGCHANGE` for non-WorkArea `spi_action` (e.g. `SPI_SETANIMATION.0` or `0`)
/// asynchronously on the Windows MTA threadpool (`windows_threading::submit`) via
/// `SendMessageTimeoutW(..., 80 ms)`, coalescing bursts without keeping an idle OS thread.
///
/// Explicitly blocks `SPI_SETWORKAREA.0` from ever reaching `HWND_BROADCAST` so Explorer's hidden
/// taskbars are never woken to overwrite secondary monitors' `rcWork`.
pub fn broadcast_setting_change_async(spi_action: u32) {
    if spi_action == SPI_SETWORKAREA.0 {
        return;
    }
    let queue_lock = setting_change_queue();
    let should_submit = {
        let mut state = queue_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !state.pending.contains(&spi_action) {
            state.pending.push(spi_action);
        }
        if state.in_flight {
            false
        } else {
            state.in_flight = true;
            true
        }
    };
    if should_submit {
        windows_threading::submit(move || {
            loop {
                let pending = {
                    let mut state = queue_lock.lock().unwrap_or_else(|e| e.into_inner());
                    if state.pending.is_empty() {
                        state.in_flight = false;
                        break;
                    }
                    std::mem::take(&mut state.pending)
                };
                for action in pending {
                    // NEVER broadcast SPI_SETWORKAREA to HWND_BROADCAST: doing so wakes
                    // explorer.exe's hidden Shell_TrayWnd / Shell_SecondaryTrayWnd and causes
                    // Explorer to reset secondary monitors' rcWork.top back to rcMonitor.top.
                    if action == SPI_SETWORKAREA.0 {
                        continue;
                    }
                    unsafe {
                        let _ = SendMessageTimeoutW(
                            HWND_BROADCAST,
                            WM_SETTINGCHANGE,
                            WPARAM(action as usize),
                            LPARAM(0),
                            SMTO_ABORTIFHUNG | SMTO_NOTIMEOUTIFNOTHUNG,
                            SETTING_CHANGE_BROADCAST_TIMEOUT_MS,
                            None,
                        );
                    }
                }
            }
        });
    }
}

/// Returns `true` when `spi_action` is permitted for asynchronous `HWND_BROADCAST` (`SPI_SETWORKAREA`
/// is strictly forbidden from `HWND_BROADCAST`).
#[inline]
pub const fn is_spi_action_allowed_for_hwnd_broadcast(spi_action: u32) -> bool {
    spi_action != SPI_SETWORKAREA.0
}

/// Notifies Explorer's tray & shell windows directly via `SendNotifyMessageW` (0 ms wait, NEVER
/// `HWND_BROADCAST`) strictly during shell shutdown/restoration so Windows Explorer reclaims its
/// restored native desktop geometry cleanly.
fn notify_explorer_workarea_nonblocking() {
    unsafe {
        for raw in find_all_tray_hwnds() {
            let tray = HWND(raw as *mut c_void);
            if !tray.0.is_null() && IsWindow(Some(tray)).as_bool() {
                let _ = SendNotifyMessageW(
                    tray,
                    WM_SETTINGCHANGE,
                    WPARAM(SPI_SETWORKAREA.0 as usize),
                    LPARAM(0),
                );
            }
        }
        let shell = GetShellWindow();
        if !shell.0.is_null() && IsWindow(Some(shell)).as_bool() {
            let _ = SendNotifyMessageW(
                shell,
                WM_SETTINGCHANGE,
                WPARAM(SPI_SETWORKAREA.0 as usize),
                LPARAM(0),
            );
        }
    }
}

/// Pure physical MenuBar height computation from logical DIP height and effective DPI (`96 = 100%`).
#[inline]
pub fn compute_menubar_height_px(height_dip: u32, dpi: u32) -> i32 {
    let effective_dpi = if dpi == 0 { 96 } else { dpi };
    let scale = (effective_dpi as f32) / 96.0;
    ((height_dip as f32) * scale).round().max(1.0) as i32
}

/// Pure physical MenuBar height computation from logical DIP height and monitor `dpi_scale`.
#[inline]
pub fn compute_menubar_height_px_for_scale(height_dip: f32, dpi_scale: f32) -> i32 {
    let effective_scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    (height_dip.max(0.0) * effective_scale).round().max(1.0) as i32
}

/// Pure per-monitor MenuBar WorkArea target computed for a display descriptor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorWorkAreaTarget {
    pub hmonitor: isize,
    pub is_primary: bool,
    pub monitor_rect: RECT,
    pub desired_work_rect: RECT,
    pub menubar_px: i32,
}

/// Computes the exact physical `rcWork` for a single display `mon`, strictly preserving its
/// virtual-desktop origin (including negative `left` on left displays and positive `top` on lower
/// stacked displays) and deducting ONLY its own DPI-scaled top MenuBar height.
pub fn compute_monitor_menubar_work_rect(
    mon: &crate::dpi::DisplayDescriptor,
    height_dip: u32,
    visible_bottom_taskbar_top: Option<i32>,
) -> MonitorWorkAreaTarget {
    let (left, top, right, bottom) = mon.metrics.monitor_rect_px();
    let scale = if mon.metrics.scale.is_finite() && mon.metrics.scale > 0.0 {
        mon.metrics.scale
    } else if mon.metrics.dpi > 0 {
        (mon.metrics.dpi as f32) / 96.0
    } else {
        1.0
    };
    let menubar_px = compute_menubar_height_px_for_scale(height_dip as f32, scale);
    let monitor_rect = RECT {
        left,
        top,
        right,
        bottom,
    };
    let work_top = top.saturating_add(menubar_px).min(bottom.saturating_sub(1));
    let work_bottom = match visible_bottom_taskbar_top {
        Some(tray_top) if tray_top > work_top && tray_top <= bottom => tray_top,
        _ => bottom,
    };
    let desired_work_rect = RECT {
        left,
        top: work_top,
        right,
        bottom: work_bottom,
    };
    MonitorWorkAreaTarget {
        hmonitor: mon.hmonitor,
        is_primary: mon.is_primary,
        monitor_rect,
        desired_work_rect,
        menubar_px,
    }
}

/// Computes MenuBar-deducted `rcWork` targets for every display in `topology`.
pub fn compute_topology_menubar_work_rects(
    topology: &crate::monitor_topology::MonitorTopology,
    height_dip: u32,
) -> Vec<MonitorWorkAreaTarget> {
    topology
        .monitors()
        .iter()
        .map(|mon| compute_monitor_menubar_work_rect(mon, height_dip, None))
        .collect()
}

/// Diagnostic classification of whether a monitor's live `rcWork` drifted from its MenuBar-deducted
/// target (used by `WM_SETTINGCHANGE(SPI_SETWORKAREA)` & `WM_DISPLAYCHANGE` anti-reset guards).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WorkAreaDriftReason {
    /// Live `rcWork` matches `desired_work` cleanly.
    None,
    /// Suppressed because `is_workarea_update_in_progress()` is `true` (breaks self-excitation).
    SuppressedSelfUpdate,
    /// Suppressed because this monitor currently hosts a true fullscreen window.
    SuppressedFullscreen,
    /// System or Explorer reset `rcWork.top` above `monitor_rect.top + menubar_px`.
    TopResetBySystem { actual_top: i32, required_top: i32 },
    /// Bottom or side edge drifted from `desired_work` (e.g. residual taskbar claim).
    BottomOrSideDrifted { actual: RECT, desired: RECT },
}

impl WorkAreaDriftReason {
    #[inline]
    pub const fn needs_reapply(self) -> bool {
        matches!(
            self,
            Self::TopResetBySystem { .. } | Self::BottomOrSideDrifted { .. }
        )
    }

    #[inline]
    pub const fn is_top_reset(self) -> bool {
        matches!(self, Self::TopResetBySystem { .. })
    }
}

/// Pure evaluator classifying whether `current_work` on a monitor drifted from `desired_work`,
/// checking `current_work.top < monitor_rect.top + menubar_px` and honoring self-update suppression
/// and fullscreen exemption.
pub fn evaluate_monitor_workarea_drift(
    monitor_rect: RECT,
    current_work: RECT,
    desired_work: RECT,
    menubar_px: i32,
    update_in_progress: bool,
    is_fullscreen: bool,
) -> WorkAreaDriftReason {
    if update_in_progress {
        return WorkAreaDriftReason::SuppressedSelfUpdate;
    }
    if is_fullscreen {
        return WorkAreaDriftReason::SuppressedFullscreen;
    }
    let required_top = monitor_rect
        .top
        .saturating_add(menubar_px.max(1))
        .min(monitor_rect.bottom.saturating_sub(1));
    if current_work.top < required_top {
        return WorkAreaDriftReason::TopResetBySystem {
            actual_top: current_work.top,
            required_top,
        };
    }
    if current_work != desired_work {
        return WorkAreaDriftReason::BottomOrSideDrifted {
            actual: current_work,
            desired: desired_work,
        };
    }
    WorkAreaDriftReason::None
}

/// Pure multi-monitor drift scanner across `topology`, returning every non-fullscreen display whose
/// `rcWork` drifted (or empty immediately when `update_in_progress` is `true`).
pub fn find_drifted_monitors(
    topology: &crate::monitor_topology::MonitorTopology,
    height_dip: u32,
    fullscreen_monitors: &[isize],
    update_in_progress: bool,
) -> Vec<(MonitorWorkAreaTarget, WorkAreaDriftReason)> {
    if update_in_progress {
        return Vec::new();
    }
    let mut drifted = Vec::new();
    for mon in topology.monitors() {
        let target = compute_monitor_menubar_work_rect(mon, height_dip, None);
        let (wl, wt, wr, wb) = mon.metrics.work_rect_px;
        let current_work = RECT {
            left: wl,
            top: wt,
            right: wr,
            bottom: wb,
        };
        let is_fs = fullscreen_monitors.contains(&mon.hmonitor);
        let reason = evaluate_monitor_workarea_drift(
            target.monitor_rect,
            current_work,
            target.desired_work_rect,
            target.menubar_px,
            false,
            is_fs,
        );
        if reason.needs_reapply() {
            drifted.push((target, reason));
        }
    }
    drifted
}

/// Read-back verification report for a single monitor's `SPI_SETWORKAREA` call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorWorkAreaApplyReport {
    pub hmonitor: isize,
    pub is_primary: bool,
    pub monitor_rect: RECT,
    pub desired_work_rect: RECT,
    pub verified_work_rect: Option<RECT>,
    pub spi_ok: bool,
    pub verified_top_matches: bool,
    pub verified_bottom_matches: bool,
    pub retries: u8,
}

const MAX_WORKAREA_VERIFY_RETRIES: u8 = 2;

/// Applies `SPI_SETWORKAREA` for `target` under `PER_MONITOR_AWARE_V2` and immediately verifies
/// via `GetMonitorInfoW` that BOTH `mi.rcWork.top == target.desired_work_rect.top` AND
/// `mi.rcWork.bottom == target.desired_work_rect.bottom` (retrying up to 2 times and logging an
/// error diagnostic if kernel read-back still mismatches). Caller MUST hold
/// [`WorkAreaReentrancyGuard`] and `ThreadDpiAwarenessGuard::enter_per_monitor_v2()`.
fn apply_monitor_workarea_verified_inner(
    target: MonitorWorkAreaTarget,
) -> (MonitorWorkAreaApplyReport, bool) {
    let required_top = target.desired_work_rect.top;
    let required_bottom = target.desired_work_rect.bottom;
    let before = query_monitor_workarea(target.hmonitor);
    if before == Some(target.desired_work_rect) {
        return (
            MonitorWorkAreaApplyReport {
                hmonitor: target.hmonitor,
                is_primary: target.is_primary,
                monitor_rect: target.monitor_rect,
                desired_work_rect: target.desired_work_rect,
                verified_work_rect: before,
                spi_ok: true,
                verified_top_matches: true,
                verified_bottom_matches: true,
                retries: 0,
            },
            false,
        );
    }

    let mut spi_ok = false;
    let mut verified_work_rect = before;
    let mut verified_top_matches = false;
    let mut verified_bottom_matches = false;
    let mut retries = 0u8;

    for attempt in 0..=MAX_WORKAREA_VERIFY_RETRIES {
        retries = attempt;
        let mut rc = target.desired_work_rect;
        spi_ok = unsafe {
            SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some(&mut rc as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .is_ok();

        verified_work_rect = query_monitor_workarea(target.hmonitor);
        verified_top_matches = verified_work_rect.is_some_and(|w| w.top == required_top);
        verified_bottom_matches = verified_work_rect.is_some_and(|w| w.bottom == required_bottom);
        if spi_ok
            && verified_top_matches
            && verified_bottom_matches
            && verified_work_rect == Some(target.desired_work_rect)
        {
            break;
        }
        if attempt < MAX_WORKAREA_VERIFY_RETRIES {
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
    }

    if spi_ok {
        mark_workarea_modified();
        WORKAREA_EPOCH.fetch_add(1, Ordering::AcqRel);
    }
    if !spi_ok || !verified_top_matches || !verified_bottom_matches {
        crate::logger::log_error(format!(
            "explorer_guard SPI_SETWORKAREA readback mismatch hmonitor=0x{:x} primary={} mon=({},{},{},{}) desired=({},{},{},{}) readback={:?} spi_ok={} top_ok={} bottom_ok={} retries={}",
            target.hmonitor,
            target.is_primary,
            target.monitor_rect.left,
            target.monitor_rect.top,
            target.monitor_rect.right,
            target.monitor_rect.bottom,
            target.desired_work_rect.left,
            target.desired_work_rect.top,
            target.desired_work_rect.right,
            target.desired_work_rect.bottom,
            verified_work_rect.map(|r| (r.left, r.top, r.right, r.bottom)),
            spi_ok,
            verified_top_matches,
            verified_bottom_matches,
            retries
        ));
    }

    (
        MonitorWorkAreaApplyReport {
            hmonitor: target.hmonitor,
            is_primary: target.is_primary,
            monitor_rect: target.monitor_rect,
            desired_work_rect: target.desired_work_rect,
            verified_work_rect,
            spi_ok,
            verified_top_matches,
            verified_bottom_matches,
            retries,
        },
        spi_ok,
    )
}

/// Enforces `work_rect` on the monitor identified by `hmonitor` via kernel `SPI_SETWORKAREA`
/// (`flags = 0`, under `PER_MONITOR_AWARE_V2`, with immediate `GetMonitorInfoW` top & bottom
/// verification and ZERO `HWND_BROADCAST`).
pub fn enforce_monitor_workarea(hmonitor: isize, work_rect: RECT) -> bool {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    if hmonitor == 0 || work_rect.right <= work_rect.left || work_rect.bottom <= work_rect.top {
        return false;
    }
    let Some(_reentrancy_guard) = WorkAreaReentrancyGuard::try_enter() else {
        return true;
    };
    let _ = capture_original_workarea_once();
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mon_rc, is_primary) = if unsafe {
        GetMonitorInfoW(HMONITOR(hmonitor as *mut c_void), &mut mi).as_bool()
    } {
        (mi.rcMonitor, (mi.dwFlags & 1) != 0)
    } else {
        (work_rect, false)
    };
    let target = MonitorWorkAreaTarget {
        hmonitor,
        is_primary,
        monitor_rect: mon_rc,
        desired_work_rect: work_rect,
        menubar_px: (work_rect.top - mon_rc.top).max(1),
    };
    let (report, _mutated) = apply_monitor_workarea_verified_inner(target);
    report.spi_ok && report.verified_top_matches && report.verified_bottom_matches
}

/// Enforces `work_rect` on the primary monitor via kernel `SystemParametersInfoW(SPI_SETWORKAREA)`
/// (`flags = 0`, under `PER_MONITOR_AWARE_V2`, with immediate `GetMonitorInfoW` read-back
/// verification and ZERO `HWND_BROADCAST`).
pub fn enforce_primary_workarea(work_rect: RECT) -> bool {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    if work_rect.right <= work_rect.left || work_rect.bottom <= work_rect.top {
        return false;
    }
    let Some(_reentrancy_guard) = WorkAreaReentrancyGuard::try_enter() else {
        return true;
    };
    let _ = capture_original_workarea_once();
    if query_primary_workarea() == Some(work_rect) {
        return true;
    }
    let primary_hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mon_rc = if !primary_hmon.is_invalid()
        && unsafe { GetMonitorInfoW(primary_hmon, &mut mi).as_bool() }
    {
        mi.rcMonitor
    } else {
        work_rect
    };
    let target = MonitorWorkAreaTarget {
        hmonitor: primary_hmon.0 as isize,
        is_primary: true,
        monitor_rect: mon_rc,
        desired_work_rect: work_rect,
        menubar_px: (work_rect.top - mon_rc.top).max(1),
    };
    let (report, _mutated) = apply_monitor_workarea_verified_inner(target);
    report.spi_ok && report.verified_top_matches
}

/// Enforces per-monitor kernel `SPI_SETWORKAREA` (`flags = 0`, under `PER_MONITOR_AWARE_V2`,
/// ZERO `HWND_BROADCAST`) deducting ONLY each display's own DPI-scaled top MenuBar height across
/// EVERY attached monitor (primary + all secondary monitors) and verifies `rcWork.top` &
/// `rcWork.bottom` via `GetMonitorInfoW`.
pub fn apply_monitor_workareas(
    menubar_height_dip: f32,
    skip_fullscreen_monitors: &HashSet<isize>,
) -> Vec<MonitorWorkAreaApplyReport> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let Some(_reentrancy_guard) = WorkAreaReentrancyGuard::try_enter() else {
        return Vec::new();
    };
    let _ = capture_original_workarea_once();
    let topology = crate::monitor_topology::MonitorTopology::enumerate_live();
    let mut reports = Vec::with_capacity(topology.len());

    for mon in topology.monitors() {
        if skip_fullscreen_monitors.contains(&mon.hmonitor) {
            continue;
        }
        let (l, t, r, b) = mon.metrics.monitor_rect_px();
        let mon_rc = RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let visible_tray_top = query_visible_bottom_taskbar_top_on_monitor(&mon_rc);
        let menubar_px = compute_menubar_height_px_for_scale(menubar_height_dip, mon.metrics.scale);
        let work_top = t.saturating_add(menubar_px).min(b.saturating_sub(1));
        let work_bottom = match visible_tray_top {
            Some(tray_top) if tray_top > work_top && tray_top <= b => tray_top,
            _ => b,
        };
        let target = MonitorWorkAreaTarget {
            hmonitor: mon.hmonitor,
            is_primary: mon.is_primary,
            monitor_rect: mon_rc,
            desired_work_rect: RECT {
                left: l,
                top: work_top,
                right: r,
                bottom: work_bottom,
            },
            menubar_px,
        };
        let (report, _mutated) = apply_monitor_workarea_verified_inner(target);
        reports.push(report);
    }

    reports
}

/// Enforces per-monitor kernel `SPI_SETWORKAREA` deducting ONLY the top MenuBar height on EVERY
/// attached display (primary AND all secondary monitors, under `PER_MONITOR_AWARE_V2`, respecting
/// each monitor's own DPI scale and virtual-desktop origin) and verifies every display via
/// `GetMonitorInfoW` (ZERO `HWND_BROADCAST`).
pub fn enforce_all_monitors_menubar_workarea_verified(
    height_dip: u32,
    skip_fullscreen_monitors: &[isize],
) -> Vec<MonitorWorkAreaApplyReport> {
    let skip_set: HashSet<isize> = skip_fullscreen_monitors.iter().copied().collect();
    apply_monitor_workareas(height_dip as f32, &skip_set)
}

/// One-shot kernel `SPI_SETWORKAREA` repair helper under `PER_MONITOR_AWARE_V2` (`flags = 0`,
/// ZERO `HWND_BROADCAST`, ZERO external window coordinate mutation).
pub fn guard_workarea_against_reset(
    height_dip: u32,
    fullscreen_monitors: &[isize],
) -> Vec<MonitorWorkAreaApplyReport> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    if is_workarea_update_in_progress() {
        return Vec::new();
    }
    let topology = crate::monitor_topology::MonitorTopology::enumerate_live();
    let mut targets_to_repair = Vec::new();

    for mon in topology.monitors() {
        if fullscreen_monitors.contains(&mon.hmonitor) {
            continue;
        }
        let (l, t, r, b) = mon.metrics.monitor_rect_px();
        let mon_rc = RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let visible_tray_top = query_visible_bottom_taskbar_top_on_monitor(&mon_rc);
        let target = compute_monitor_menubar_work_rect(mon, height_dip, visible_tray_top);
        let Some(current_work) = query_monitor_workarea(mon.hmonitor) else {
            continue;
        };
        let drift = evaluate_monitor_workarea_drift(
            target.monitor_rect,
            current_work,
            target.desired_work_rect,
            target.menubar_px,
            false,
            false,
        );
        if drift.needs_reapply() {
            targets_to_repair.push(target);
        }
    }

    if targets_to_repair.is_empty() {
        return Vec::new();
    }

    let Some(_reentrancy_guard) = WorkAreaReentrancyGuard::try_enter() else {
        return Vec::new();
    };
    let _ = capture_original_workarea_once();

    let mut reports = Vec::with_capacity(targets_to_repair.len());
    for target in targets_to_repair {
        let (report, _mutated) = apply_monitor_workarea_verified_inner(target);
        reports.push(report);
    }
    reports
}

/// Enforces per-monitor `SPI_SETWORKAREA` deducting ONLY the top MenuBar height on every
/// attached monitor (primary AND secondary: `top = mon.top + round(height_dip * dpi_scale)`,
/// `bottom = mon.bottom`). Returns the number of monitors updated or already aligned.
pub fn enforce_all_monitors_menubar_workarea(height_dip: u32) -> usize {
    let reports = enforce_all_monitors_menubar_workarea_verified(height_dip, &[]);
    reports
        .iter()
        .filter(|r| r.verified_top_matches || r.spi_ok)
        .count()
}

/// Pure helper computing the exact `SetWindowPos` rectangle `(x, y, width, height)` for a
/// currently maximized (`IsZoomed`) window so its visible DWM extended frame aligns flush with
/// `target_work` without clipping or leaving invisible-border margins around the edges.
pub fn compute_zoomed_window_pos_rect(
    target_work: RECT,
    window_rect: RECT,
    extended_frame_rect: Option<RECT>,
) -> (i32, i32, i32, i32) {
    const MAX_BORDER_INSET_PX: i32 = 24;
    let (inset_l, inset_t, inset_r, inset_b) = match extended_frame_rect {
        Some(ext) if ext.right > ext.left && ext.bottom > ext.top => (
            (ext.left - window_rect.left).clamp(0, MAX_BORDER_INSET_PX),
            (ext.top - window_rect.top).clamp(0, MAX_BORDER_INSET_PX),
            (window_rect.right - ext.right).clamp(0, MAX_BORDER_INSET_PX),
            (window_rect.bottom - ext.bottom).clamp(0, MAX_BORDER_INSET_PX),
        ),
        _ => (0, 0, 0, 0),
    };

    let left = target_work.left - inset_l;
    let top = target_work.top - inset_t;
    let right = target_work.right + inset_r;
    let bottom = target_work.bottom + inset_b;
    (left, top, (right - left).max(1), (bottom - top).max(1))
}

/// Immediately refreshes all currently visible, maximized (`IsZoomed != 0`) top-level application
/// windows on the primary monitor so they snap flush to `target_work`.
pub fn refresh_maximized_windows(target_work: RECT) -> usize {
    if target_work.right <= target_work.left || target_work.bottom <= target_work.top {
        return 0;
    }

    let primary_hmon = unsafe {
        MonitorFromPoint(
            POINT {
                x: target_work.left.saturating_add(1),
                y: target_work.top.saturating_add(1),
            },
            MONITOR_DEFAULTTOPRIMARY,
        )
    };
    refresh_maximized_windows_on_monitor(primary_hmon.0 as isize, target_work)
}

/// Immediately refreshes all currently visible, maximized (`IsZoomed != 0`) top-level application
/// windows belonging to monitor `target_hmonitor` so they snap flush to `target_work`.
pub fn refresh_maximized_windows_on_monitor(target_hmonitor: isize, target_work: RECT) -> usize {
    if target_hmonitor == 0
        || target_work.right <= target_work.left
        || target_work.bottom <= target_work.top
    {
        return 0;
    }

    let current_pid = unsafe { GetCurrentProcessId() };

    struct RefreshCtx {
        current_pid: u32,
        target_hmon: isize,
        target_work: RECT,
        refreshed: usize,
    }

    unsafe extern "system" fn enum_zoomed_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut RefreshCtx) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || unsafe { IsIconic(hwnd) }.as_bool()
            || !unsafe { IsZoomed(hwnd) }.as_bool()
        {
            return BOOL(1);
        }

        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || pid == ctx.current_pid {
            return BOOL(1);
        }

        let mut cloaked: u32 = 0;
        let _ = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                size_of::<u32>() as u32,
            )
        };
        if cloaked != 0 {
            return BOOL(1);
        }

        let mut class_buf = [0u16; 96];
        let cls_len = unsafe { GetClassNameW(hwnd, &mut class_buf) } as usize;
        let class_name = utf16_slice_to_string(&class_buf[..cls_len]);
        if matches!(
            class_name.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "NotifyIconOverflowWindow"
                | "TopLevelWindowForOverflowXamlIsland"
                | "XamlExplorerHostIslandWindow"
        ) {
            return BOOL(1);
        }

        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0 {
            return BOOL(1);
        }

        let win_hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if win_hmon.is_invalid() || (win_hmon.0 as isize) != ctx.target_hmon {
            return BOOL(1);
        }

        let mut win_rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut win_rc) }.is_err() {
            return BOOL(1);
        }
        let mut ext_rc = RECT::default();
        let ext_opt = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut ext_rc as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
        }
        .is_ok()
        .then_some(ext_rc);

        // Never touch a TrueFullscreen window (whether borderless `!WS_CAPTION` or maximized `F11`
        // retaining `WS_CAPTION | WS_MAXIMIZE` whose `win_rc.top > mi.rcMonitor.top - 4`) on exit.
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(win_hmon, &mut mi).as_bool() } {
            let vis = ext_opt.unwrap_or(win_rc);
            let covers_mon = crate::window_tracker::rect_covers_monitor_with_tolerance(
                (vis.left, vis.top, vis.right, vis.bottom),
                (
                    mi.rcMonitor.left,
                    mi.rcMonitor.top,
                    mi.rcMonitor.right,
                    mi.rcMonitor.bottom,
                ),
                1,
            );
            let is_standard_overhanging_zoomed = (style & WS_CAPTION.0) == WS_CAPTION.0
                && win_rc.top <= mi.rcMonitor.top.saturating_sub(4);
            if covers_mon && !is_standard_overhanging_zoomed {
                return BOOL(1);
            }
        }

        let (x, y, w, h) = compute_zoomed_window_pos_rect(ctx.target_work, win_rc, ext_opt);
        if win_rc.left == x
            && win_rc.top == y
            && (win_rc.right - win_rc.left) == w
            && (win_rc.bottom - win_rc.top) == h
        {
            return BOOL(1);
        }

        let mut wp = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        if unsafe { GetWindowPlacement(hwnd, &mut wp) }.is_ok()
            && unsafe { SetWindowPlacement(hwnd, &wp) }.is_ok()
        {
            ctx.refreshed += 1;
        }
        BOOL(1)
    }

    let mut ctx = RefreshCtx {
        current_pid,
        target_hmon: target_hmonitor,
        target_work,
        refreshed: 0,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_zoomed_proc),
            LPARAM(&mut ctx as *mut RefreshCtx as isize),
        );
    }
    ctx.refreshed
}

/// Captures `Shell_TrayWnd`'s original `ABM_GETSTATE` value (once) and switches the native
/// Windows taskbar to `ABS_AUTOHIDE` via `SHAppBarMessage(ABM_SETSTATE)` so `explorer.exe`
/// releases its fixed ~48 DIP bottom WorkArea reservation on primary & secondary monitors.
fn backup_and_enable_native_taskbar_autohide() {
    let Some(tray_hwnd) = find_explorer_primary_tray_hwnd() else {
        return;
    };

    let mut get_abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: tray_hwnd,
        ..Default::default()
    };
    let original_state = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut get_abd) };

    // Record the original state BEFORE mutating Explorer so panic / crash / Ctrl+C always restores it.
    {
        let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        if reg.original_tray_state.is_none() {
            reg.original_tray_state = Some(original_state);
        }
    }

    if (original_state & (ABS_AUTOHIDE as usize)) == 0 {
        {
            let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
            reg.tray_state_modified = true;
        }
        let mut set_abd = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: tray_hwnd,
            lParam: LPARAM((original_state | (ABS_AUTOHIDE as usize)) as isize),
            ..Default::default()
        };
        unsafe {
            let _ = SHAppBarMessage(ABM_SETSTATE, &mut set_abd);
        }
    }
}

/// Restores `Shell_TrayWnd`'s original `SHAppBarMessage(ABM_SETSTATE)` value if modified.
/// Idempotent and safe to invoke from normal exit, `Drop`, panic hook, console Ctrl+C, or hotkey.
pub fn restore_original_tray_state() {
    let orig_opt = {
        let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        if !reg.tray_state_modified {
            return;
        }
        reg.tray_state_modified = false;
        reg.original_tray_state.take()
    };

    let Some(original_state) = orig_opt else {
        return;
    };
    let Some(tray_hwnd) = find_explorer_primary_tray_hwnd() else {
        return;
    };

    let mut set_abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: tray_hwnd,
        lParam: LPARAM(original_state as isize),
        ..Default::default()
    };
    unsafe {
        let _ = SHAppBarMessage(ABM_SETSTATE, &mut set_abd);
    }
}

/// Restores the saved pre-shell `rcWork` rectangles for **ALL** displays (primary AND every
/// secondary monitor) if modified, returning every restored `(hmonitor, original_rc_work)`.
///
/// Always updates kernel work areas with flags `0` under `PER_MONITOR_AWARE_V2` (NEVER synchronous
/// `SPIF_SENDCHANGE` and NEVER `HWND_BROADCAST` `SPI_SETWORKAREA`), notifying Explorer directly
/// via non-blocking `SendNotifyMessageW` on exit.
pub fn restore_all_original_workareas(_synchronous_broadcast: bool) -> Vec<(isize, RECT)> {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let (orig_opt, per_monitor) = {
        let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        if !reg.workarea_modified {
            return Vec::new();
        }
        reg.workarea_modified = false;
        let cloned_per_mon: Vec<(isize, RECT)> = reg
            .original_monitor_workareas
            .iter()
            .map(|(&h, &r)| (h, r))
            .collect();
        (reg.original_workarea, cloned_per_mon)
    };

    let _reentrancy_guard = WorkAreaReentrancyGuard::try_enter();
    let mut restored = Vec::with_capacity(per_monitor.len() + 1);
    for (hmon, mut rect) in per_monitor {
        if rect.right <= rect.left || rect.bottom <= rect.top {
            continue;
        }
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some(&mut rect as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        restored.push((hmon, rect));
    }

    if let Some(mut orig_rect) = orig_opt
        && orig_rect.right > orig_rect.left
        && orig_rect.bottom > orig_rect.top
    {
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some(&mut orig_rect as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        if !restored.iter().any(|(_, r)| *r == orig_rect) {
            let primary_hmon =
                unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
            restored.push((primary_hmon.0 as isize, orig_rect));
        }
    }

    if !restored.is_empty() {
        WORKAREA_EPOCH.fetch_add(1, Ordering::AcqRel);
        notify_explorer_workarea_nonblocking();
    }

    restored
}

/// Restores the saved pre-shell primary & secondary monitor `SPI_GETWORKAREA` rectangles if modified.
///
/// Always updates kernel work areas with flags `0` (NEVER synchronous `SPIF_SENDCHANGE`) so a hung
/// third-party top-level window can never stall clean exit or `emergency_restore_all` for 5,000 ms.
/// When `synchronous_broadcast` is `false` (panic / Ctrl+C / emergency paths), sends a non-blocking
/// `SendNotifyMessageW(HWND_BROADCAST, ...)`; when `true`, notifies Explorer immediately via
/// `SendNotifyMessageW` and dispatches the bounded 80 ms `SendMessageTimeoutW(HWND_BROADCAST, ...)`
/// asynchronously on the background worker thread.
pub fn restore_original_workarea(synchronous_broadcast: bool) -> Option<RECT> {
    let orig_primary = {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        if !reg.workarea_modified {
            return None;
        }
        reg.original_workarea
    };
    let restored = restore_all_original_workareas(synchronous_broadcast);
    if orig_primary.is_some() {
        orig_primary
    } else {
        restored.first().map(|(_, r)| *r)
    }
}

/// Hints the Windows Memory Manager to trim cold startup/teardown pages from the current process's
/// working set (`SetProcessWorkingSetSizeEx(GetCurrentProcess(), -1, -1, 0)`), returning unused
/// one-time initialization slabs (DX12 shader setup, DirectWrite font tables, ICU metadata) to the
/// OS standby list without capping active working-set growth.
pub fn trim_process_working_set() -> bool {
    unsafe {
        SetProcessWorkingSetSizeEx(
            GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
            SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        )
        .is_ok()
    }
}

/// Records an HWND that has been hidden so [`emergency_restore_all`] will restore it.
pub(crate) fn register_hidden_hwnd(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    push_unique(&mut reg.hidden_hwnds, hwnd);
}

/// Removes an HWND from the hidden restoration list (e.g. after clean restoration).
pub(crate) fn unregister_hidden_hwnd(hwnd: isize) {
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    reg.hidden_hwnds.retain(|&h| h != hwnd);
}

/// Registers an AppBar HWND in the global emergency restoration registry so
/// panic / Ctrl+C / escape hotkey will ALWAYS call `SHAppBarMessage(ABM_REMOVE)`.
pub fn register_appbar_hwnd(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    push_unique(&mut reg.registered_appbars, hwnd);
}

/// Removes an AppBar HWND from the global emergency restoration registry after clean `ABM_REMOVE`.
pub fn unregister_appbar_hwnd(hwnd: isize) {
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    reg.registered_appbars.retain(|&h| h != hwnd);
}

/// Idempotently restores the Windows desktop & taskbar in exact lossless order:
/// 1. Unregisters every tracked AppBar across all monitors (`SHAppBarMessage(ABM_REMOVE)`),
/// 2. Restores `Shell_TrayWnd`'s original `SHAppBarMessage(ABM_SETSTATE)`,
/// 3. Shows every hidden Explorer/desktop HWND (`ShowWindow(..., SW_SHOW)`),
/// 4. Restores **every** monitor's original `rcWork` (`SPI_SETWORKAREA`).
///
/// Safe to invoke from any thread, panic hook, console control handler, hotkey
/// handler, or `Drop` implementation.
pub fn emergency_restore_all() {
    crate::appbar::emergency_clear_menubar_appbars();

    // Restore Windows minimize animation (`SPI_SETANIMATION`) and any cloaked (`LWA_ALPHA = 1`)
    // windows before releasing overlays.
    crate::genie_hook::restore_system_minimize_animation();
    crate::genie_guards::emergency_restore_min_animate();
    crate::genie_guards::emergency_restore_all_layered_cloaks();

    // Run extra registered restoration hooks (e.g. WPN native toast suppression restoration).
    run_extra_emergency_restore_hooks();

    // Signal any attached read-only `tray_tap.dll` Watchdog inside `explorer.exe` to detach and
    // unload cleanly BEFORE restoring taskbar visibility / AppBar state.
    crate::tray::emergency_stop_tray_tap();

    // Destroy any active `Shell_TrayWnd` proxy FIRST so Explorer is the sole `Shell_TrayWnd`
    // before restoring taskbar state and visibility.
    let had_tray_proxy = crate::tray::has_active_tray_proxy();
    crate::tray::emergency_destroy_tray_proxy();

    // Disarm the event-driven keep-hidden hook FIRST so restoration never races re-hiding.
    let was_hidden = HID_SHELL_WINDOWS.swap(false, Ordering::AcqRel);
    mark_autohide_settled(true);
    let tray_guard_tid = TRAY_GUARD_THREAD_ID.swap(0, Ordering::AcqRel);
    if tray_guard_tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tray_guard_tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
    clear_tracked_tray_hwnds();

    let (hidden, appbars) = {
        let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        (
            std::mem::take(&mut reg.hidden_hwnds),
            std::mem::take(&mut reg.registered_appbars),
        )
    };

    // 1. Remove our top MenuBar AppBar FIRST so Explorer can reclaim its layout cleanly.
    for raw in appbars {
        remove_single_appbar(raw);
    }

    // 2. Restore original taskbar auto-hide/always-on-top state via ABM_SETSTATE.
    restore_original_tray_state();

    // 3. Show hidden Explorer taskbar and desktop icon windows.
    for raw in hidden {
        restore_single_hwnd(raw);
    }
    let _ = crate::dock_click::restore_all_app_hidden_windows();

    // Defensive sweep: if ExplorerGuard previously hid taskbars, ensure primary &
    // secondary tray windows are visible even if a crash occurred mid-engage.
    if was_hidden {
        for raw in find_all_tray_hwnds() {
            restore_single_hwnd(raw);
        }
    }

    // Hand the tray back: every application registered its icon with OUR (now destroyed)
    // `Shell_TrayWnd` proxy, so Explorer's native tray is empty until they re-register. One
    // non-blocking `TaskbarCreated` broadcast makes them do so immediately.
    if had_tray_proxy {
        crate::tray::broadcast_taskbar_created();
    }

    // 4. Restore original work areas for ALL monitors (primary + every secondary monitor).
    let _ = restore_all_original_workareas(false);
}

fn restore_single_hwnd(raw: isize) {
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut c_void);
    unsafe {
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

fn remove_single_appbar(raw: isize) {
    if raw == 0 {
        return;
    }
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: HWND(raw as *mut c_void),
        ..Default::default()
    };
    unsafe {
        let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
    }
}

unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> BOOL {
    match ctrl_type {
        CTRL_C_EVENT
        | CTRL_BREAK_EVENT
        | CTRL_CLOSE_EVENT
        | CTRL_LOGOFF_EVENT
        | CTRL_SHUTDOWN_EVENT => {
            emergency_restore_all();
        }
        _ => {}
    }
    // Return FALSE so default termination still proceeds after we have restored Explorer.
    BOOL(0)
}

/// Configuration for [`ExplorerGuard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExplorerGuardOptions {
    /// Hide `Shell_TrayWnd` and all `Shell_SecondaryTrayWnd` windows via `SW_HIDE`.
    pub hide_taskbar: bool,
    /// Hide the desktop icon `SysListView32` (`--hide-desktop-icons`) via `SW_HIDE`.
    pub hide_desktop_icons: bool,
    /// When `true`, [`ExplorerGuard::engage`] installs all four fail-safe restoration paths and
    /// captures original workarea state WITHOUT hiding `Shell_TrayWnd`/`Shell_SecondaryTrayWnd`
    /// or mutating `ABM_SETSTATE` yet. Call [`ExplorerGuard::hide_taskbars_now`] strictly AFTER
    /// Dock Frame 0 is presented (`on_frame_drawn`) for an atomic 0 ms taskbar handoff.
    pub defer_taskbar_hide: bool,
}

impl Default for ExplorerGuardOptions {
    fn default() -> Self {
        Self {
            hide_taskbar: true,
            hide_desktop_icons: false,
            defer_taskbar_hide: false,
        }
    }
}

struct ExplorerGuardInner {
    hidden_hwnds: Vec<isize>,
    tray_guard: Option<TaskbarKeepHiddenGuard>,
    taskbars_hidden: bool,
    restored: bool,
}

/// RAII safety guard that hides Explorer taskbar (and optionally desktop icons) via
/// `ShowWindowAsync(SW_HIDE)` — NEVER killing `explorer.exe` — and guarantees restoration on
/// drop, panic, Ctrl+C, or escape hotkey.
///
/// Supports atomic deferred hiding (`ExplorerGuardOptions { defer_taskbar_hide: true, .. }`):
/// wrap in `Arc<ExplorerGuard>` and invoke [`Self::hide_taskbars_now`] from Dock's Frame-0
/// `on_frame_drawn` callback strictly after `surface.present()`.
pub struct ExplorerGuard {
    hide_taskbar: bool,
    inner: Mutex<ExplorerGuardInner>,
}

impl ExplorerGuard {
    /// Installs global panic hook (preserving existing hook output) and
    /// `SetConsoleCtrlHandler` (`CTRL_C`, `CTRL_BREAK`, `CTRL_CLOSE`, `CTRL_LOGOFF`,
    /// `CTRL_SHUTDOWN`) calling [`emergency_restore_all`].
    ///
    /// Idempotent: calling multiple times only installs the hooks once.
    pub fn install_panic_and_ctrlc_hooks() {
        HOOKS_INSTALLED.call_once(|| {
            let prev_hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |panic_info| {
                emergency_restore_all();
                prev_hook(panic_info);
            }));

            unsafe {
                let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), true);
            }
        });
    }

    /// Engages the guard according to `options`.
    ///
    /// Automatically calls [`Self::install_panic_and_ctrlc_hooks`] and
    /// [`capture_original_workarea_once`] first so crashes during startup cannot leave the user
    /// without a taskbar. When `options.defer_taskbar_hide` is `true`, native taskbars remain
    /// untouched until [`Self::hide_taskbars_now`] is called.
    pub fn engage(options: ExplorerGuardOptions) -> Result<Self> {
        Self::install_panic_and_ctrlc_hooks();
        let _ = capture_original_workarea_once();

        let guard = Self {
            hide_taskbar: options.hide_taskbar,
            inner: Mutex::new(ExplorerGuardInner {
                hidden_hwnds: Vec::new(),
                tray_guard: None,
                taskbars_hidden: false,
                restored: false,
            }),
        };

        if options.hide_taskbar {
            if options.defer_taskbar_hide {
                crate::logger::log_info(
                    "ExplorerGuard::engage(hide_taskbar=true, defer_taskbar_hide=true) armed fail-safe hooks; deferring taskbar SW_HIDE until Dock Frame 0",
                );
            } else {
                let _ = guard.hide_taskbars_now();
            }
        }

        if options.hide_desktop_icons
            && let Some(listview) = find_desktop_listview_hwnd()
        {
            let mut inner = guard.inner.lock().unwrap_or_else(|e| e.into_inner());
            hide_and_track(listview, &mut inner.hidden_hwnds);
        }

        Ok(guard)
    }

    /// Executes `SW_HIDE` on `Shell_TrayWnd` and all `Shell_SecondaryTrayWnd` windows and arms
    /// the background keep-hidden guard (`SetWinEventHook` + `ABM_SETSTATE(ABS_AUTOHIDE)`).
    ///
    /// Idempotent, thread-safe (`&self`), and non-blocking (`< 0.5 ms`): safe to call directly
    /// from Dock's Frame-0 `on_frame_drawn` callback (strictly after `surface.present()`).
    /// Returns `true` if this invocation performed the taskbar hide, or `false` if taskbars were
    /// already hidden, `hide_taskbar` was `false`, or this guard was already restored.
    pub fn hide_taskbars_now(&self) -> bool {
        self.hide_taskbars_with_finder(find_all_tray_hwnds, true, true)
    }

    fn hide_taskbars_with_finder<F>(
        &self,
        find_trays: F,
        start_guard_thread: bool,
        enable_autohide: bool,
    ) -> bool
    where
        F: FnOnce() -> Vec<isize>,
    {
        if !self.hide_taskbar {
            return false;
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.restored || inner.taskbars_hidden {
            return false;
        }
        inner.taskbars_hidden = true;

        let trays = find_trays();
        let shell_pid = shell_owner_pid();
        crate::logger::log_info(format!(
            "ExplorerGuard::hide_taskbars_now() shell_owner_pid={shell_pid:?} trays={:?}",
            trays
                .iter()
                .map(|h| format!("0x{h:x}"))
                .collect::<Vec<_>>()
        ));
        for &raw in &trays {
            record_tracked_tray_hwnd(raw);
        }
        HID_SHELL_WINDOWS.store(true, Ordering::Release);
        for raw in trays.iter().copied() {
            hide_and_track(raw, &mut inner.hidden_hwnds);
        }
        if start_guard_thread {
            match TaskbarKeepHiddenGuard::start_async(enable_autohide && !trays.is_empty()) {
                Ok(guard) => inner.tray_guard = Some(guard),
                Err(err) => {
                    eprintln!("[shell-win32] warning: TaskbarKeepHiddenGuard failed: {err}");
                }
            }
        }
        true
    }

    /// Returns `true` once this guard has hidden native taskbars (either immediately on `engage`
    /// or via [`Self::hide_taskbars_now`]) and has not yet been restored.
    pub fn are_taskbars_hidden(&self) -> bool {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.taskbars_hidden && !inner.restored
    }

    /// Returns a snapshot of the HWNDs currently tracked as hidden by this guard instance.
    pub fn hidden_hwnds(&self) -> Vec<isize> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .hidden_hwnds
            .clone()
    }

    /// Explicitly restores the native taskbar state (`ABM_SETSTATE`), hidden windows (`SW_SHOW`),
    /// and original primary monitor `rcWork`. Idempotent and thread-safe (`&self`).
    pub fn restore_now(&self) {
        let (was_taskbars_hidden, tray_guard, hidden_hwnds) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.restored {
                return;
            }
            inner.restored = true;
            let was_hidden = inner.taskbars_hidden;
            inner.taskbars_hidden = false;
            (
                was_hidden,
                inner.tray_guard.take(),
                std::mem::take(&mut inner.hidden_hwnds),
            )
        };

        // Disarm and join TaskbarKeepHiddenGuard FIRST so Explorer's taskbar cannot be re-hidden
        // while we restore ABM_SETSTATE and SW_SHOW.
        if self.hide_taskbar && was_taskbars_hidden {
            HID_SHELL_WINDOWS.store(false, Ordering::Release);
            mark_autohide_settled(true);
            if let Some(mut guard) = tray_guard {
                guard.stop();
            }
            clear_tracked_tray_hwnds();
        }

        // Ensure original tray auto-hide state is restored BEFORE showing Shell_TrayWnd so
        // Explorer immediately reclaims its native taskbar geometry cleanly.
        restore_original_tray_state();

        for raw in hidden_hwnds {
            unregister_hidden_hwnd(raw);
            restore_single_hwnd(raw);
        }
        let _ = crate::dock_click::restore_all_app_hidden_windows();
        if self.hide_taskbar && was_taskbars_hidden {
            let mut tray_extras = find_all_tray_hwnds();
            {
                let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
                let taken = std::mem::take(&mut reg.hidden_hwnds);
                let mut keep = Vec::new();
                for raw in taken {
                    if tray_extras.contains(&raw)
                        || is_tray_window_class(HWND(raw as *mut c_void))
                    {
                        push_unique(&mut tray_extras, raw);
                    } else {
                        keep.push(raw);
                    }
                }
                reg.hidden_hwnds = keep;
            }
            for raw in tray_extras {
                restore_single_hwnd(raw);
            }
        }

        // Tray hand-back on the normal exit path: once no `Shell_TrayWnd` proxy remains, the
        // applications that registered with us must re-register with Explorer's native tray.
        if !crate::tray::has_active_tray_proxy() {
            crate::tray::broadcast_taskbar_created();
        }

        let still_hidden = {
            let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
            !reg.hidden_hwnds.is_empty()
        };
        if !still_hidden {
            HID_SHELL_WINDOWS.store(false, Ordering::Release);
            let no_appbars = {
                let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
                reg.registered_appbars.is_empty()
            };
            if no_appbars {
                for (hmon, orig_work) in restore_all_original_workareas(true) {
                    if hmon != 0 {
                        let _ = refresh_maximized_windows_on_monitor(hmon, orig_work);
                    } else {
                        let _ = refresh_maximized_windows(orig_work);
                    }
                }
            }
        }
    }

    /// Explicitly restores the native taskbar state (`ABM_SETSTATE`), hidden windows (`SW_SHOW`),
    /// and original primary monitor `rcWork`. Idempotent.
    pub fn restore(&mut self) {
        self.restore_now();
    }
}

impl Drop for ExplorerGuard {
    fn drop(&mut self) {
        self.restore_now();
    }
}

fn hide_and_track(raw: isize, local: &mut Vec<isize>) {
    if raw == 0 || local.contains(&raw) {
        return;
    }
    // Register BEFORE hiding so even a crash immediately after hiding restores it.
    register_hidden_hwnd(raw);
    local.push(raw);
    let hwnd = HWND(raw as *mut c_void);
    hide_tray_window_async(hwnd);
}

/// Pure offline descriptor of a discovered top-level window for multi-monitor Explorer tray
/// enumeration tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscoveredTrayCandidate<'a> {
    pub hwnd: isize,
    pub class_name: &'a str,
    pub pid: u32,
    pub is_own_process: bool,
    pub is_explorer_binary: bool,
}

/// Pure deduplicated multi-monitor tray collection matching `Shell_TrayWnd` and **ALL**
/// `Shell_SecondaryTrayWnd` instances (2, 3, or more displays) while excluding own-process proxy
/// windows and non-Explorer windows.
///
/// Merges matches against `shell_owner_pid` AND secondary `explorer.exe` PIDs so a second or third
/// `Shell_SecondaryTrayWnd` is NEVER dropped when `Shell_TrayWnd` already matched.
pub fn collect_explorer_tray_hwnds_pure(
    candidates: &[DiscoveredTrayCandidate<'_>],
    shell_owner_pid: Option<u32>,
) -> Vec<isize> {
    let mut out = Vec::new();
    for cand in candidates {
        if cand.hwnd == 0 || cand.is_own_process {
            continue;
        }
        if cand.class_name != "Shell_TrayWnd" && cand.class_name != "Shell_SecondaryTrayWnd" {
            continue;
        }
        let pid_matches = shell_owner_pid.is_none_or(|expected| cand.pid == expected);
        if (pid_matches || cand.is_explorer_binary) && !out.contains(&cand.hwnd) {
            out.push(cand.hwnd);
        }
    }
    out
}

/// Pure offline hide/restore state ledger modeling `RestoreRegistry` + `emergency_restore_all()`
/// across primary `Shell_TrayWnd` and multiple `Shell_SecondaryTrayWnd` handles (2, 3+ displays).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TrayHideRestoreLedger {
    hidden_hwnds: Vec<isize>,
    restored_hwnds: Vec<isize>,
}

impl TrayHideRestoreLedger {
    /// Records and returns every newly hidden tray HWND (deduplicated, preserving discovery order).
    pub fn hide_all(&mut self, tray_hwnds: &[isize]) -> Vec<isize> {
        let mut newly_hidden = Vec::new();
        for &hwnd in tray_hwnds {
            if hwnd != 0 && !self.hidden_hwnds.contains(&hwnd) {
                self.hidden_hwnds.push(hwnd);
                newly_hidden.push(hwnd);
            }
        }
        newly_hidden
    }

    #[inline]
    pub fn hidden_hwnds(&self) -> &[isize] {
        &self.hidden_hwnds
    }

    /// Drains all hidden tray HWNDs (primary + all secondary taskbars) and records them as restored.
    pub fn emergency_restore_all(&mut self) -> Vec<isize> {
        let drained = std::mem::take(&mut self.hidden_hwnds);
        for &hwnd in &drained {
            if !self.restored_hwnds.contains(&hwnd) {
                self.restored_hwnds.push(hwnd);
            }
        }
        drained
    }

    #[inline]
    pub fn restored_hwnds(&self) -> &[isize] {
        &self.restored_hwnds
    }
}

/// Exhaustively enumerates Explorer's `Shell_TrayWnd` and **ALL** `Shell_SecondaryTrayWnd` HWNDs
/// (2, 3, or more displays) by combining looping `FindWindowExW` over both classes AND a
/// top-level `EnumWindows` class-name sweep, excluding only our own process proxy windows.
///
/// Merges matches against `shell_owner_pid()` (`GetShellWindow()`) AND any additional non-self
/// `explorer.exe` tray windows so a 2nd or 3rd `Shell_SecondaryTrayWnd` can NEVER be skipped.
pub fn find_all_tray_hwnds() -> Vec<isize> {
    let expected_pid = shell_owner_pid();
    let mut hwnds = Vec::new();

    let mut try_record = |hwnd: HWND| {
        if hwnd.0.is_null() || is_own_process_hwnd(hwnd) {
            return;
        }
        let raw = hwnd.0 as isize;
        if hwnds.contains(&raw) {
            return;
        }
        if is_valid_explorer_tray_hwnd(hwnd, expected_pid) || is_explorer_exe_hwnd(hwnd) {
            hwnds.push(raw);
        }
    };

    unsafe {
        // 1. Looping `FindWindowExW` over `Shell_TrayWnd`.
        let mut prev_primary: Option<HWND> = None;
        for _ in 0..64 {
            let Ok(primary) =
                FindWindowExW(None, prev_primary, w!("Shell_TrayWnd"), PCWSTR::null())
            else {
                break;
            };
            if primary.0.is_null() {
                break;
            }
            try_record(primary);
            prev_primary = Some(primary);
        }

        // 2. Looping `FindWindowExW` over ALL `Shell_SecondaryTrayWnd` instances (2, 3, ...).
        let mut prev_sec: Option<HWND> = None;
        for _ in 0..64 {
            let Ok(sec) = FindWindowExW(
                None,
                prev_sec,
                w!("Shell_SecondaryTrayWnd"),
                PCWSTR::null(),
            ) else {
                break;
            };
            if sec.0.is_null() {
                break;
            }
            try_record(sec);
            prev_sec = Some(sec);
        }

        // 3. Belt-and-suspenders `EnumWindows` sweep matching `Shell_TrayWnd` /
        //    `Shell_SecondaryTrayWnd` across all top-level Z-order bands.
        struct EnumTrayCtx {
            expected_pid: Option<u32>,
            found: Vec<HWND>,
        }
        unsafe extern "system" fn enum_tray_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = unsafe { &mut *(lparam.0 as *mut EnumTrayCtx) };
            if !hwnd.0.is_null()
                && !is_own_process_hwnd(hwnd)
                && is_tray_window_class(hwnd)
                && (is_valid_explorer_tray_hwnd(hwnd, ctx.expected_pid)
                    || is_explorer_exe_hwnd(hwnd))
            {
                ctx.found.push(hwnd);
            }
            BOOL(1)
        }
        let mut enum_ctx = EnumTrayCtx {
            expected_pid,
            found: Vec::with_capacity(8),
        };
        let _ = EnumWindows(
            Some(enum_tray_proc),
            LPARAM(&mut enum_ctx as *mut EnumTrayCtx as isize),
        );
        for h in enum_ctx.found {
            try_record(h);
        }
    }
    hwnds
}

/// Computes normalized BT.709 luminance `[0.0, 1.0]` over a top-down 32bpp `BGRA` buffer.
pub fn compute_bgra_mean_luma(bgra: &[u8]) -> f32 {
    let chunks = bgra.as_chunks::<4>().0;
    if chunks.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0_f64;
    for &[b, g, r, _a] in chunks {
        let luma = (0.0722 * f64::from(b) + 0.7152 * f64::from(g) + 0.2126 * f64::from(r)) / 255.0;
        sum += luma;
    }
    (sum / (chunks.len() as f64)) as f32
}

/// Captures Windows' live desktop wallpaper (`Progman` via `PrintWindow(PW_RENDERFULLCONTENT)`),
/// downscaling cleanly into a `target_w x target_h` top-down 32bpp `BGRA` buffer (with
/// `SPI_GETDESKWALLPAPER` file decode fallback if needed).
pub fn capture_desktop_wallpaper_bgra(target_w: u32, target_h: u32) -> Option<Vec<u8>> {
    let out_w = target_w.clamp(16, 1024);
    let out_h = target_h.clamp(16, 1024);

    if let Ok(progman) = unsafe { FindWindowW(w!("Progman"), PCWSTR::null()) }
        && !progman.0.is_null()
    {
        let mut rc = RECT::default();
        if unsafe { GetWindowRect(progman, &mut rc) }.is_ok() {
            let src_w = rc.right - rc.left;
            let src_h = rc.bottom - rc.top;
            if src_w > 0
                && src_h > 0
                && let Ok(screen_dc) = OwnedScreenDc::acquire()
                && let Ok(src_dc) = OwnedCompatDc::create_compatible(Some(screen_dc.0))
                && let Ok(dst_dc) = OwnedCompatDc::create_compatible(Some(screen_dc.0))
            {
                let src_bmp = unsafe { CreateCompatibleBitmap(screen_dc.0, src_w, src_h) };
                if !src_bmp.0.is_null() {
                    let _src_guard = OwnedHBitmap(src_bmp);
                    let _src_sel = SelectedGdiObject::select(&src_dc, HGDIOBJ(src_bmp.0));
                    let printed = unsafe {
                        PrintWindow(progman, src_dc.0, PRINT_WINDOW_FLAGS(2))
                    }
                    .as_bool();
                    if printed {
                        let bmi = BITMAPINFO {
                            bmiHeader: BITMAPINFOHEADER {
                                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                                biWidth: out_w as i32,
                                biHeight: -(out_h as i32),
                                biPlanes: 1,
                                biBitCount: 32,
                                biCompression: BI_RGB.0,
                                ..Default::default()
                            },
                            ..Default::default()
                        };
                        let mut ptr: *mut c_void = std::ptr::null_mut();
                        if let Ok(dst_bmp) = unsafe {
                            CreateDIBSection(
                                Some(dst_dc.0),
                                &bmi,
                                DIB_RGB_COLORS,
                                &mut ptr,
                                None,
                                0,
                            )
                        } && !dst_bmp.0.is_null()
                            && !ptr.is_null()
                        {
                            let _dst_guard = OwnedHBitmap(dst_bmp);
                            let _dst_sel = SelectedGdiObject::select(&dst_dc, HGDIOBJ(dst_bmp.0));
                            unsafe {
                                let _ = SetStretchBltMode(dst_dc.0, HALFTONE);
                                let ok = StretchBlt(
                                    dst_dc.0,
                                    0,
                                    0,
                                    out_w as i32,
                                    out_h as i32,
                                    Some(src_dc.0),
                                    0,
                                    0,
                                    src_w,
                                    src_h,
                                    SRCCOPY,
                                );
                                let _ = GdiFlush();
                                if ok.as_bool() {
                                    let len = (out_w as usize) * (out_h as usize) * 4;
                                    let bgra =
                                        std::slice::from_raw_parts(ptr as *const u8, len).to_vec();
                                    if bgra.as_chunks::<4>().0.iter().any(|px| px[0] | px[1] | px[2] != 0)
                                    {
                                        return Some(bgra);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Fallback: decode user wallpaper file configured via SPI_GETDESKWALLPAPER using WIC.
    let mut wp_buf = [0u16; 520];
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            wp_buf.len() as u32,
            Some(wp_buf.as_mut_ptr() as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if !ok {
        return None;
    }
    let wp_path = utf16_slice_to_string(&wp_buf);
    if wp_path.trim().is_empty() {
        return None;
    }
    let bytes = std::fs::read(wp_path.trim()).ok()?;
    let rgba = crate::tray::decode_image_bytes_wic(&bytes).ok()?;
    let scaled = crate::tray::downscale_icon_rgba(rgba, out_w.max(out_h));
    let mut bgra = Vec::with_capacity(scaled.pixels.len());
    for &[r, g, b, a] in scaled.pixels.as_chunks::<4>().0 {
        bgra.extend_from_slice(&[b, g, r, a]);
    }
    Some(bgra)
}

/// Locates the desktop icon `SysListView32` window (`Progman -> SHELLDLL_DefView -> SysListView32`,
/// falling back to enumerating top-level `WorkerW -> SHELLDLL_DefView -> SysListView32`).
pub fn find_desktop_listview_hwnd() -> Option<isize> {
    unsafe {
        if let Ok(progman) = FindWindowW(w!("Progman"), PCWSTR::null())
            && !progman.0.is_null()
            && let Some(lv) = find_defview_listview(progman)
        {
            return Some(lv);
        }

        let mut found: isize = 0;
        let _ = EnumWindows(
            Some(enum_workerw_proc),
            LPARAM(&mut found as *mut isize as isize),
        );
        if found != 0 { Some(found) } else { None }
    }
}

unsafe fn find_defview_listview(parent: HWND) -> Option<isize> {
    let defview = unsafe {
        FindWindowExW(
            Some(parent),
            None,
            w!("SHELLDLL_DefView"),
            PCWSTR::null(),
        )
        .ok()?
    };
    if defview.0.is_null() {
        return None;
    }
    let listview = unsafe {
        FindWindowExW(
            Some(defview),
            None,
            w!("SysListView32"),
            PCWSTR::null(),
        )
        .ok()?
    };
    if listview.0.is_null() {
        None
    } else {
        Some(listview.0 as isize)
    }
}

unsafe extern "system" fn enum_workerw_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let mut class_buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut class_buf) } as usize;
    if len == 0 {
        return BOOL(1);
    }
    let class_name = utf16_slice_to_string(&class_buf[..len]);
    if class_name == "WorkerW"
        && let Some(lv) = unsafe { find_defview_listview(hwnd) }
    {
        unsafe {
            *(lparam.0 as *mut isize) = lv;
        }
        return BOOL(0);
    }
    BOOL(1)
}

/// Registers the global emergency escape hotkey **`Ctrl + Alt + Shift + Q`** on `hwnd`.
///
/// Pass `hwnd = 0` to register on the calling thread's message queue (`WM_HOTKEY`).
pub fn register_escape_hotkey(hwnd: isize, id: i32) -> Result<()> {
    let target = if hwnd == 0 {
        None
    } else {
        Some(HWND(hwnd as *mut c_void))
    };
    let mods: HOT_KEY_MODIFIERS = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
    unsafe { RegisterHotKey(target, id, mods, ESCAPE_HOTKEY_VK) }
        .map_err(|e| ShellWin32Error::win32("RegisterHotKey(Ctrl+Alt+Shift+Q)", e))
}

/// Unregisters a previously registered escape hotkey.
pub fn unregister_escape_hotkey(hwnd: isize, id: i32) {
    let target = if hwnd == 0 {
        None
    } else {
        Some(HWND(hwnd as *mut c_void))
    };
    unsafe {
        let _ = UnregisterHotKey(target, id);
    }
}

/// Background listener for the global **`Ctrl + Alt + Shift + Q`** emergency escape hotkey.
///
/// On hotkey press, immediately calls [`emergency_restore_all()`], marks
/// [`Self::is_triggered()`] as `true`, and invokes the caller's callback.
pub struct EscapeHotkeyListener {
    thread_id: Arc<AtomicU32>,
    triggered: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl EscapeHotkeyListener {
    /// Starts a background Win32 message-loop thread listening for `Ctrl + Alt + Shift + Q`.
    pub fn start<F>(on_trigger: F) -> Result<Self>
    where
        F: FnOnce() + Send + 'static,
    {
        let (tx, rx) = mpsc::sync_channel::<Result<u32>>(1);
        let thread_id = Arc::new(AtomicU32::new(0));
        let triggered = Arc::new(AtomicBool::new(false));

        let tid_clone = Arc::clone(&thread_id);
        let trig_clone = Arc::clone(&triggered);

        let join_handle = thread::Builder::new()
            .name("shell-win32-escape-hotkey".into())
            .spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                tid_clone.store(tid, Ordering::Release);

                if let Err(err) = register_escape_hotkey(0, ESCAPE_HOTKEY_ID) {
                    let _ = tx.send(Err(err));
                    return;
                }
                let _ = tx.send(Ok(tid));

                let mut callback = Some(on_trigger);
                let mut msg = MSG::default();
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        if msg.message == WM_HOTKEY && msg.wParam == WPARAM(ESCAPE_HOTKEY_ID as usize)
                        {
                            emergency_restore_all();
                            trig_clone.store(true, Ordering::Release);
                            if let Some(cb) = callback.take() {
                                cb();
                            }
                            break;
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                unregister_escape_hotkey(0, ESCAPE_HOTKEY_ID);
            })
            .map_err(|e| ShellWin32Error::InvalidState(format!("spawn hotkey thread: {e}")))?;

        match rx.recv() {
            Ok(Ok(_tid)) => Ok(Self {
                thread_id,
                triggered,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(ShellWin32Error::InvalidState(
                    "escape hotkey thread terminated before startup".into(),
                ))
            }
        }
    }

    /// Returns `true` if `Ctrl + Alt + Shift + Q` has been triggered.
    pub fn is_triggered(&self) -> bool {
        self.triggered.load(Ordering::Acquire)
    }
}

impl Drop for EscapeHotkeyListener {
    fn drop(&mut self) {
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

/// Parsed Win32 global hotkey specification (e.g. `"Alt+Space"`, `"Ctrl+Alt+Space"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeySpec {
    /// Win32 `HOT_KEY_MODIFIERS` bitmask (`MOD_ALT`, `MOD_CONTROL`, `MOD_SHIFT`, `MOD_WIN`).
    pub modifiers: u32,
    /// Win32 Virtual-Key code (`VK_*`).
    pub vk: u32,
    /// Normalized display label (e.g. `"Alt+Space"`).
    pub label: String,
}

impl HotkeySpec {
    /// Default Spotlight launcher hotkey (`Alt + Space`).
    pub fn default_spotlight() -> Self {
        Self {
            modifiers: MOD_ALT.0,
            vk: SPOTLIGHT_DEFAULT_VK,
            label: "Alt+Space".into(),
        }
    }

    /// Returns Win32 `HOT_KEY_MODIFIERS` including `MOD_NOREPEAT`.
    pub fn win32_modifiers(&self) -> HOT_KEY_MODIFIERS {
        HOT_KEY_MODIFIERS(self.modifiers) | MOD_NOREPEAT
    }
}

/// Parses a human-readable hotkey string such as `"Alt+Space"`, `"Ctrl+Space"`,
/// `"Ctrl+Alt+Space"`, or `"Ctrl+Shift+K"` into a [`HotkeySpec`].
pub fn parse_hotkey_spec(spec: &str) -> Result<HotkeySpec> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(ShellWin32Error::InvalidState(
            "hotkey specification cannot be empty".into(),
        ));
    }

    let mut mods: u32 = 0;
    let mut vk: Option<(u32, String)> = None;
    let mut mod_labels: Vec<&'static str> = Vec::new();

    for raw_token in trimmed.split('+') {
        let token = raw_token.trim();
        if token.is_empty() {
            return Err(ShellWin32Error::InvalidState(format!(
                "empty token in hotkey spec '{spec}'"
            )));
        }
        match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => {
                if (mods & MOD_CONTROL.0) == 0 {
                    mods |= MOD_CONTROL.0;
                    mod_labels.push("Ctrl");
                }
            }
            "alt" | "option" => {
                if (mods & MOD_ALT.0) == 0 {
                    mods |= MOD_ALT.0;
                    mod_labels.push("Alt");
                }
            }
            "shift" => {
                if (mods & MOD_SHIFT.0) == 0 {
                    mods |= MOD_SHIFT.0;
                    mod_labels.push("Shift");
                }
            }
            "win" | "super" | "meta" | "cmd" => {
                if (mods & MOD_WIN.0) == 0 {
                    mods |= MOD_WIN.0;
                    mod_labels.push("Win");
                }
            }
            other => {
                if vk.is_some() {
                    return Err(ShellWin32Error::InvalidState(format!(
                        "multiple primary keys in hotkey spec '{spec}'"
                    )));
                }
                let parsed = parse_vk_token(other).ok_or_else(|| {
                    ShellWin32Error::InvalidState(format!(
                        "unknown key '{token}' in hotkey spec '{spec}'"
                    ))
                })?;
                vk = Some(parsed);
            }
        }
    }

    if mods == 0 {
        return Err(ShellWin32Error::InvalidState(format!(
            "hotkey spec '{spec}' must include at least one modifier (Ctrl/Alt/Shift/Win)"
        )));
    }
    let (vk_code, key_label) = vk.ok_or_else(|| {
        ShellWin32Error::InvalidState(format!("hotkey spec '{spec}' is missing a key"))
    })?;

    let mut parts: Vec<String> = mod_labels.into_iter().map(String::from).collect();
    parts.push(key_label);

    Ok(HotkeySpec {
        modifiers: mods,
        vk: vk_code,
        label: parts.join("+"),
    })
}

fn parse_vk_token(lower: &str) -> Option<(u32, String)> {
    match lower {
        "space" | "spacebar" => Some((0x20, "Space".into())),
        "tab" => Some((0x09, "Tab".into())),
        "enter" | "return" => Some((0x0D, "Enter".into())),
        "esc" | "escape" => Some((0x1B, "Esc".into())),
        "backtick" | "grave" | "`" => Some((0xC0, "`".into())),
        "slash" | "/" => Some((0xBF, "/".into())),
        _ => {
            if lower.len() == 1 {
                let b = lower.as_bytes()[0];
                if b.is_ascii_lowercase() {
                    let upper = b.to_ascii_uppercase();
                    return Some((upper as u32, (upper as char).to_string()));
                }
                if b.is_ascii_digit() {
                    return Some((b as u32, (b as char).to_string()));
                }
            }
            if let Some(rest) = lower.strip_prefix('f')
                && let Ok(n) = rest.parse::<u32>()
                && (1..=24).contains(&n)
            {
                return Some((0x6F + n, format!("F{n}")));
            }
            None
        }
    }
}

/// Multi-hotkey background listener managing BOTH:
/// - `ESCAPE_HOTKEY_ID` (`Ctrl + Alt + Shift + Q`) — always required; immediately executes
///   [`emergency_restore_all()`] and invokes `on_escape`.
/// - `SPOTLIGHT_HOTKEY_ID` (default `Alt + Space`, configurable via `--launcher-hotkey`) —
///   invokes `on_spotlight()` repeatedly without stopping the escape listener.
pub struct GlobalHotkeyListener {
    thread_id: Arc<AtomicU32>,
    escape_triggered: Arc<AtomicBool>,
    escape_registered: bool,
    spotlight_registered: bool,
    join_handle: Option<JoinHandle<()>>,
}

impl GlobalHotkeyListener {
    /// Starts the background Win32 message-loop thread listening for `Ctrl + Alt + Shift + Q`
    /// emergency escape and optional `spotlight_spec`.
    ///
    /// Resilient against `ERROR_HOTKEY_ALREADY_REGISTERED`: if either hotkey is already held by
    /// another process, logs a warning to `stderr` while still registering the other hotkey and
    /// keeping the `WM_HOTKEY` loop active for both `ESCAPE_HOTKEY_ID` and `SPOTLIGHT_HOTKEY_ID`.
    pub fn start<FE, FS>(
        spotlight_spec: Option<HotkeySpec>,
        on_escape: FE,
        on_spotlight: FS,
    ) -> Result<Self>
    where
        FE: FnOnce() + Send + 'static,
        FS: Fn() + Send + 'static,
    {
        let (tx, rx) = mpsc::sync_channel::<Result<(u32, bool, bool)>>(1);
        let thread_id = Arc::new(AtomicU32::new(0));
        let escape_triggered = Arc::new(AtomicBool::new(false));

        let tid_clone = Arc::clone(&thread_id);
        let trig_clone = Arc::clone(&escape_triggered);

        let join_handle = thread::Builder::new()
            .name("shell-win32-global-hotkeys".into())
            .spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                tid_clone.store(tid, Ordering::Release);

                let escape_registered = match register_escape_hotkey(0, ESCAPE_HOTKEY_ID) {
                    Ok(()) => true,
                    Err(err) => {
                        eprintln!(
                            "[shell-win32] warning: RegisterHotKey(Ctrl+Alt+Shift+Q) failed ({err}); keeping WM_HOTKEY pump active for Spotlight & direct WM_HOTKEY delivery"
                        );
                        false
                    }
                };

                let spotlight_registered = if let Some(ref spec) = spotlight_spec {
                    match unsafe {
                        RegisterHotKey(None, SPOTLIGHT_HOTKEY_ID, spec.win32_modifiers(), spec.vk)
                    } {
                        Ok(()) => true,
                        Err(err) => {
                            eprintln!(
                                "[shell-win32] warning: RegisterHotKey({}) failed ({err}); Spotlight hotkey disabled while WM_HOTKEY pump remains active",
                                spec.label
                            );
                            false
                        }
                    }
                } else {
                    false
                };

                let _ = tx.send(Ok((tid, escape_registered, spotlight_registered)));

                let mut escape_cb = Some(on_escape);
                let mut msg = MSG::default();
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        if msg.message == WM_HOTKEY {
                            if msg.wParam == WPARAM(ESCAPE_HOTKEY_ID as usize) {
                                emergency_restore_all();
                                trig_clone.store(true, Ordering::Release);
                                if let Some(cb) = escape_cb.take() {
                                    cb();
                                }
                                break;
                            } else if msg.wParam == WPARAM(SPOTLIGHT_HOTKEY_ID as usize) {
                                on_spotlight();
                                continue;
                            }
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }

                if spotlight_registered {
                    unregister_escape_hotkey(0, SPOTLIGHT_HOTKEY_ID);
                }
                if escape_registered {
                    unregister_escape_hotkey(0, ESCAPE_HOTKEY_ID);
                }
            })
            .map_err(|e| {
                ShellWin32Error::InvalidState(format!("spawn global hotkey thread: {e}"))
            })?;

        match rx.recv() {
            Ok(Ok((_tid, escape_registered, spotlight_registered))) => Ok(Self {
                thread_id,
                escape_triggered,
                escape_registered,
                spotlight_registered,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(ShellWin32Error::InvalidState(
                    "global hotkey thread terminated before startup".into(),
                ))
            }
        }
    }

    /// Returns `true` if `Ctrl + Alt + Shift + Q` has been triggered.
    pub fn is_escape_triggered(&self) -> bool {
        self.escape_triggered.load(Ordering::Acquire)
    }

    /// Returns `true` if `Ctrl + Alt + Shift + Q` was successfully registered with Windows.
    pub fn is_escape_registered(&self) -> bool {
        self.escape_registered
    }

    /// Returns `true` if the Spotlight hotkey was successfully registered with Windows.
    pub fn is_spotlight_registered(&self) -> bool {
        self.spotlight_registered
    }
}

impl Drop for GlobalHotkeyListener {
    fn drop(&mut self) {
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

const INSTANCE_REPLACE_EVENT_NAME: PCWSTR = w!("Local\\RuneMacShellReplaceEvent");

/// Signals any previously running live `shell-app` instance to restore native Windows shell
/// state cleanly (`emergency_restore_all()`) and exit. Returns `true` if an active instance
/// event was found and signaled.
pub fn signal_previous_shell_instance() -> bool {
    unsafe {
        if let Ok(raw) = OpenEventW(EVENT_MODIFY_STATE, false, INSTANCE_REPLACE_EVENT_NAME)
            && let Some(handle) = OwnedHandle::from_raw(raw)
        {
            let _ = SetEvent(handle.0);
            return true;
        }
    }
    false
}

/// Listens for `Local\RuneMacShellReplaceEvent` on a background thread so a newly launched
/// `shell-app` cleanly hands over control and the older instance restores & exits without
/// `taskkill /F`.
pub struct InstanceReplaceListener {
    stop_event: isize,
    join_handle: Option<JoinHandle<()>>,
}

impl InstanceReplaceListener {
    /// Starts the named-event replace listener and invokes `on_replace` if another live
    /// instance requests handoff.
    pub fn start<F>(on_replace: F) -> Result<Self>
    where
        F: FnOnce() + Send + 'static,
    {
        let replace_raw_handle = unsafe {
            CreateEventW(None, false, false, INSTANCE_REPLACE_EVENT_NAME).map_err(|e| {
                ShellWin32Error::win32("CreateEventW(RuneMacShellReplaceEvent)", e)
            })?
        };
        let replace_guard = OwnedHandle::from_raw(replace_raw_handle).ok_or_else(|| {
            ShellWin32Error::InvalidState("CreateEventW(RuneMacShellReplaceEvent) null".into())
        })?;
        let _ = unsafe { ResetEvent(replace_guard.0) };

        let stop_raw_handle = unsafe {
            CreateEventW(None, true, false, None)
                .map_err(|e| ShellWin32Error::win32("CreateEventW(InstanceReplaceStop)", e))?
        };
        let stop_guard = OwnedHandle::from_raw(stop_raw_handle).ok_or_else(|| {
            ShellWin32Error::InvalidState("CreateEventW(InstanceReplaceStop) null".into())
        })?;

        let replace_raw = replace_guard.0.0 as isize;
        let stop_raw = stop_guard.0.0 as isize;

        let join_handle = thread::Builder::new()
            .name("shell-instance-replace".to_string())
            .spawn(move || {
                let replace_h = HANDLE(replace_raw as *mut c_void);
                let _replace_owned = OwnedHandle::from_raw(replace_h);
                let stop_h = HANDLE(stop_raw as *mut c_void);
                let handles = [replace_h, stop_h];
                let wait_res = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                drop(_replace_owned);
                if wait_res == WAIT_OBJECT_0 {
                    on_replace();
                }
            })
            .map_err(|e| ShellWin32Error::InvalidState(format!("spawn instance replace thread: {e}")))?;

        // Thread now owns `replace_guard`; `Self::drop` owns `stop_guard`.
        let _ = replace_guard.into_raw();
        let _ = stop_guard.into_raw();

        Ok(Self {
            stop_event: stop_raw,
            join_handle: Some(join_handle),
        })
    }
}

impl Drop for InstanceReplaceListener {
    fn drop(&mut self) {
        if self.stop_event != 0 {
            let stop_h = HANDLE(self.stop_event as *mut c_void);
            let _stop_owned = OwnedHandle::from_raw(stop_h);
            unsafe {
                let _ = SetEvent(stop_h);
            }
            if let Some(handle) = self.join_handle.take() {
                let _ = handle.join();
            }
            self.stop_event = 0;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    static TEST_STATE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    pub(crate) fn lock_test_state() -> std::sync::MutexGuard<'static, ()> {
        TEST_STATE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn is_appbar_hwnd_registered(hwnd: isize) -> bool {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.registered_appbars.contains(&hwnd)
    }

    #[test]
    fn emergency_restore_is_idempotent_and_drains_registry() {
        let _state_guard = TEST_STATE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Use sentinel non-window values (IsWindow returns false) so we never
        // disturb the user's live desktop during unit tests.
        register_hidden_hwnd(0x0000_0000);
        register_appbar_hwnd(0x0000_0000);

        // Register a bogus non-existent HWND value to verify registry tracking & drain.
        let fake_hwnd = 0x7FFF_1234isize;
        register_hidden_hwnd(fake_hwnd);
        register_hidden_hwnd(fake_hwnd); // deduplicated
        {
            let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
            assert_eq!(
                reg.hidden_hwnds.iter().filter(|&&h| h == fake_hwnd).count(),
                1
            );
        }

        // First call drains everything cleanly.
        emergency_restore_all();
        {
            let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
            assert!(reg.hidden_hwnds.is_empty());
            assert!(reg.registered_appbars.is_empty());
        }

        // Calling again is completely idempotent and must not panic.
        emergency_restore_all();
        emergency_restore_all();
    }

    #[test]
    fn panic_and_ctrlc_hooks_install_is_idempotent() {
        ExplorerGuard::install_panic_and_ctrlc_hooks();
        ExplorerGuard::install_panic_and_ctrlc_hooks();
    }

    #[test]
    fn guard_options_defaults_are_safe() {
        let opts = ExplorerGuardOptions::default();
        assert!(opts.hide_taskbar);
        assert!(!opts.hide_desktop_icons);
        assert!(!opts.defer_taskbar_hide);
    }

    #[test]
    fn zoomed_window_pos_rect_aligns_visible_frame_to_target_workarea() {
        let target_work = RECT {
            left: 0,
            top: 56,
            right: 3840,
            bottom: 2160,
        };

        // 1. Standard Win32 / Chromium WS_MAXIMIZE window with 8px invisible border insets.
        let win_rc = RECT {
            left: -8,
            top: 48,
            right: 3848,
            bottom: 2072,
        };
        let ext_rc = RECT {
            left: 0,
            top: 56,
            right: 3840,
            bottom: 2064,
        };
        let (x, y, w, h) = compute_zoomed_window_pos_rect(target_work, win_rc, Some(ext_rc));
        assert_eq!((x, y, w, h), (-8, 48, 3856, 2120));
        // Resulting visible bottom edge = y + h - inset_b = 48 + 2120 - 8 = 2160 == target_work.bottom!
        assert_eq!(y + h - 8, target_work.bottom);

        // 2. Borderless maximized window with zero invisible insets (ext == win).
        let (x0, y0, w0, h0) = compute_zoomed_window_pos_rect(target_work, ext_rc, Some(ext_rc));
        assert_eq!((x0, y0, w0, h0), (0, 56, 3840, 2104));

        // 3. Fallback when DWM extended frame is unavailable.
        let (xf, yf, wf, hf) = compute_zoomed_window_pos_rect(target_work, win_rc, None);
        assert_eq!((xf, yf, wf, hf), (0, 56, 3840, 2104));
    }

    #[test]
    fn workarea_reentrancy_guard_blocks_nested_entry_and_resets_on_drop() {
        assert!(!is_workarea_update_in_progress());
        {
            let guard = WorkAreaReentrancyGuard::try_enter().expect("first enter must succeed");
            assert!(is_workarea_update_in_progress());
            assert!(
                WorkAreaReentrancyGuard::try_enter().is_none(),
                "re-entrant enter must be blocked"
            );
            drop(guard);
        }
        assert!(!is_workarea_update_in_progress());
    }

    #[test]
    fn parse_hotkey_spec_valid_and_invalid_inputs() {
        let alt_space = parse_hotkey_spec("Alt+Space").expect("Alt+Space should parse");
        assert_eq!(alt_space.modifiers, MOD_ALT.0);
        assert_eq!(alt_space.vk, 0x20);
        assert_eq!(alt_space.label, "Alt+Space");

        let ctrl_space = parse_hotkey_spec("  ctrl + space ").expect("Ctrl+Space should parse");
        assert_eq!(ctrl_space.modifiers, MOD_CONTROL.0);
        assert_eq!(ctrl_space.vk, 0x20);
        assert_eq!(ctrl_space.label, "Ctrl+Space");

        let combo = parse_hotkey_spec("Ctrl+Alt+Shift+F12").expect("F12 combo should parse");
        assert_eq!(combo.modifiers, MOD_CONTROL.0 | MOD_ALT.0 | MOD_SHIFT.0);
        assert_eq!(combo.vk, 0x7B);
        assert_eq!(combo.label, "Ctrl+Alt+Shift+F12");

        let letter = parse_hotkey_spec("Win+k").expect("Win+K should parse");
        assert_eq!(letter.modifiers, MOD_WIN.0);
        assert_eq!(letter.vk, b'K' as u32);
        assert_eq!(letter.label, "Win+K");

        assert!(parse_hotkey_spec("").is_err());
        assert!(parse_hotkey_spec("Space").is_err()); // missing modifier
        assert!(parse_hotkey_spec("Ctrl+Alt").is_err()); // missing key
        assert!(parse_hotkey_spec("Ctrl+A+B").is_err()); // multiple keys
        assert!(parse_hotkey_spec("Ctrl+NotAKey").is_err());
    }

    #[test]
    fn capture_original_workarea_is_idempotent_and_non_empty() {
        let first = capture_original_workarea_once().expect("SPI_GETWORKAREA should succeed");
        let second = capture_original_workarea_once().expect("cached workarea should return");
        assert_eq!(first, second);
        assert!(first.right > first.left);
        assert!(first.bottom > first.top);

        let live = query_primary_workarea().expect("query_primary_workarea should succeed");
        assert!(live.right > live.left);
        assert!(live.bottom > live.top);
    }

    #[test]
    fn tracked_tray_hwnd_table_records_matches_and_clears_lock_free() {
        let _state_guard = TEST_STATE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        clear_tracked_tray_hwnds();
        assert!(!is_tracked_tray_hwnd(0));
        assert!(!is_tracked_tray_hwnd(0x1234));

        record_tracked_tray_hwnd(0);
        record_tracked_tray_hwnd(0x1234);
        record_tracked_tray_hwnd(0x1234);
        record_tracked_tray_hwnd(0x5678);

        assert!(is_tracked_tray_hwnd(0x1234));
        assert!(is_tracked_tray_hwnd(0x5678));
        assert!(!is_tracked_tray_hwnd(0x9ABC));

        clear_tracked_tray_hwnds();
        assert!(!is_tracked_tray_hwnd(0x1234));
        assert!(!is_tracked_tray_hwnd(0x5678));
    }

    #[test]
    fn tray_keep_hidden_guard_auto_rehides_tracked_dummy_hwnd_and_releases_on_stop() {
        use std::time::{Duration, Instant};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, PM_REMOVE, WS_EX_TOOLWINDOW, WS_POPUP,
        };

        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _state_guard = TEST_STATE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        struct DummyGuardCleanup {
            hwnd: HWND,
            guard: Option<TaskbarKeepHiddenGuard>,
        }
        impl Drop for DummyGuardCleanup {
            fn drop(&mut self) {
                HID_SHELL_WINDOWS.store(false, Ordering::Release);
                if let Some(mut g) = self.guard.take() {
                    g.stop();
                }
                clear_tracked_tray_hwnds();
                unregister_hidden_hwnd(self.hwnd.0 as isize);
                unsafe {
                    if !self.hwnd.0.is_null() {
                        let _ = DestroyWindow(self.hwnd);
                    }
                }
            }
        }

        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let dummy = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("shell-win32-tray-keep-hidden-test"),
                WS_POPUP,
                -32000,
                -32000,
                16,
                16,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW dummy window")
        };

        let mut cleanup = DummyGuardCleanup {
            hwnd: dummy,
            guard: None,
        };
        let dummy_raw = dummy.0 as isize;
        clear_tracked_tray_hwnds();
        record_tracked_tray_hwnd(dummy_raw);
        HID_SHELL_WINDOWS.store(true, Ordering::Release);

        // `skip_own_process = false` so this in-process dummy window receives the exact same
        // `SetWinEventHook` (`EVENT_OBJECT_SHOW` -> `ShowWindowAsync(SW_HIDE)`) pipeline without
        // touching the user's real `Shell_TrayWnd` (`run_startup_settle_timers = false`).
        let guard =
            TaskbarKeepHiddenGuard::start_internal(false, false).expect("start dummy tray guard");
        cleanup.guard = Some(guard);

        let pump_window_msgs = || {
            let mut msg = MSG::default();
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        };

        unsafe {
            let _ = ShowWindow(dummy, SW_SHOW);
        }
        let deadline = Instant::now() + Duration::from_millis(800);
        let mut hidden_by_guard = false;
        while Instant::now() < deadline {
            pump_window_msgs();
            if !unsafe { IsWindowVisible(dummy) }.as_bool() {
                hidden_by_guard = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            hidden_by_guard,
            "TaskbarKeepHiddenGuard must automatically re-hide a tracked window after SW_SHOW"
        );

        // Disarm & stop guard, then verify SW_SHOW remains visible without being re-hidden.
        HID_SHELL_WINDOWS.store(false, Ordering::Release);
        if let Some(mut g) = cleanup.guard.take() {
            g.stop();
        }
        clear_tracked_tray_hwnds();
        unregister_hidden_hwnd(dummy_raw);

        unsafe {
            let _ = ShowWindow(dummy, SW_SHOW);
        }
        let settle = Instant::now() + Duration::from_millis(80);
        while Instant::now() < settle {
            pump_window_msgs();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            unsafe { IsWindowVisible(dummy) }.as_bool(),
            "dummy window must stay visible once TaskbarKeepHiddenGuard is stopped"
        );
    }

    #[test]
    fn explorer_exe_path_fallback_matches_only_explorer_binary() {
        use std::path::Path;

        assert!(is_explorer_exe_path(Path::new(r"C:\Windows\explorer.exe")));
        assert!(is_explorer_exe_path(Path::new(r"C:\WINDOWS\EXPLORER.EXE")));
        assert!(!is_explorer_exe_path(Path::new(
            r"E:\Coding\WindowsEx\target\release\shell-app.exe"
        )));
        assert!(!is_explorer_exe_path(Path::new(
            r"C:\Tools\my_explorer.exe"
        )));
        assert!(!is_explorer_exe_path(Path::new(r"C:\Windows\explorer.dll")));
        assert!(!is_explorer_exe_path(Path::new("")));
    }

    #[test]
    fn tray_keep_hidden_guard_resolves_ga_root_child_handles_reorder_and_fast_watchdog() {
        use std::time::{Duration, Instant};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HWND_TOP, PM_REMOVE, WS_CHILD, WS_EX_TOOLWINDOW,
            WS_POPUP,
        };

        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _state_guard = TEST_STATE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        struct ParentChildCleanup {
            parent: HWND,
            guard: Option<TaskbarKeepHiddenGuard>,
        }
        impl Drop for ParentChildCleanup {
            fn drop(&mut self) {
                HID_SHELL_WINDOWS.store(false, Ordering::Release);
                if let Some(mut g) = self.guard.take() {
                    g.stop();
                }
                clear_tracked_tray_hwnds();
                unregister_hidden_hwnd(self.parent.0 as isize);
                unsafe {
                    if !self.parent.0.is_null() {
                        let _ = DestroyWindow(self.parent);
                    }
                }
            }
        }

        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let parent = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("shell-win32-tray-ga-root-parent"),
                WS_POPUP,
                -32000,
                -32000,
                32,
                32,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW parent dummy")
        };
        let child = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("shell-win32-tray-ga-root-child"),
                WS_CHILD,
                0,
                0,
                16,
                16,
                Some(parent),
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW child dummy")
        };

        let mut cleanup = ParentChildCleanup {
            parent,
            guard: None,
        };
        let parent_raw = parent.0 as isize;
        clear_tracked_tray_hwnds();
        record_tracked_tray_hwnd(parent_raw);
        HID_SHELL_WINDOWS.store(true, Ordering::Release);

        // 1. Verify GA_ROOT resolution maps Win11 XAML-style child HWNDs back to tracked parent
        //    across SHOW, LOCATIONCHANGE, and REORDER events.
        assert_eq!(
            resolve_tray_target_hwnd(child, EVENT_OBJECT_SHOW),
            Some(parent)
        );
        assert_eq!(
            resolve_tray_target_hwnd(child, EVENT_OBJECT_LOCATIONCHANGE),
            Some(parent)
        );
        assert_eq!(
            resolve_tray_target_hwnd(child, EVENT_OBJECT_REORDER),
            Some(parent)
        );
        assert_eq!(
            resolve_tray_target_hwnd(parent, EVENT_OBJECT_REORDER),
            Some(parent)
        );

        let pump_window_msgs = || {
            let mut msg = MSG::default();
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        };

        // 2. Verify ultra-lightweight safety-net check re-hides a visible tracked parent without
        //    touching unrelated system windows (`allow_rediscover = false`).
        unsafe {
            let _ = ShowWindow(parent, SW_SHOW);
        }
        pump_window_msgs();
        assert!(unsafe { IsWindowVisible(parent) }.as_bool());
        verify_tracked_taskbars_hidden_fast(false);
        let deadline_fast = Instant::now() + Duration::from_millis(500);
        let mut hidden_by_fast_watchdog = false;
        while Instant::now() < deadline_fast {
            pump_window_msgs();
            if !unsafe { IsWindowVisible(parent) }.as_bool() {
                hidden_by_fast_watchdog = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            hidden_by_fast_watchdog,
            "verify_tracked_taskbars_hidden_fast must re-hide visible tracked parent"
        );

        // 3. Start TaskbarKeepHiddenGuard and verify both child-show (GA_ROOT) and parent Z-order
        //    reorder (`EVENT_OBJECT_REORDER` / `SWP_SHOWWINDOW`) re-hide the parent automatically.
        let guard =
            TaskbarKeepHiddenGuard::start_internal(false, false).expect("start guard for ga_root");
        cleanup.guard = Some(guard);

        unsafe {
            let _ = SetWindowPos(
                parent,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let _ = ShowWindow(child, SW_SHOW);
        }
        let deadline_guard = Instant::now() + Duration::from_millis(800);
        let mut hidden_by_guard = false;
        while Instant::now() < deadline_guard {
            pump_window_msgs();
            if !unsafe { IsWindowVisible(parent) }.as_bool() {
                hidden_by_guard = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            hidden_by_guard,
            "TaskbarKeepHiddenGuard must re-hide parent on child GA_ROOT show / parent reorder"
        );
    }

    #[test]
    fn deferred_taskbar_hide_arms_hooks_without_hiding_until_hide_taskbars_now_and_is_idempotent() {
        use std::time::{Duration, Instant};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, PM_REMOVE, WS_EX_TOOLWINDOW, WS_POPUP,
        };

        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _state_guard = TEST_STATE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        struct DummyCleanup(HWND);
        impl Drop for DummyCleanup {
            fn drop(&mut self) {
                HID_SHELL_WINDOWS.store(false, Ordering::Release);
                clear_tracked_tray_hwnds();
                unregister_hidden_hwnd(self.0.0 as isize);
                unsafe {
                    if !self.0.0.is_null() {
                        let _ = DestroyWindow(self.0);
                    }
                }
            }
        }

        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let dummy = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("shell-win32-deferred-tray-handoff-test"),
                WS_POPUP,
                -32000,
                -32000,
                16,
                16,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW dummy tray window")
        };
        let _cleanup = DummyCleanup(dummy);
        let dummy_raw = dummy.0 as isize;
        unsafe {
            let _ = ShowWindow(dummy, SW_SHOW);
        }
        assert!(unsafe { IsWindowVisible(dummy) }.as_bool());

        let pump = || {
            let mut msg = MSG::default();
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        };

        // 1. Engage with `defer_taskbar_hide = true`: hooks armed, NO taskbar hidden yet!
        let guard = Arc::new(
            ExplorerGuard::engage(ExplorerGuardOptions {
                hide_taskbar: true,
                hide_desktop_icons: false,
                defer_taskbar_hide: true,
            })
            .expect("deferred engage must succeed"),
        );
        assert!(
            !guard.are_taskbars_hidden(),
            "deferred engage must NOT hide taskbars before Dock Frame 0"
        );
        assert!(
            !are_shell_taskbars_hidden(),
            "global HID_SHELL_WINDOWS must remain false until hide_taskbars_now()"
        );
        assert!(guard.hidden_hwnds().is_empty());
        assert!(unsafe { IsWindowVisible(dummy) }.as_bool());

        // 2. Simulate Dock Frame-0 `on_frame_drawn` invoking `hide_taskbars_now` via `&self`:
        //    use the dummy HWND finder so the user's real taskbar is never disturbed.
        assert!(guard.hide_taskbars_with_finder(|| vec![dummy_raw], false, false));
        assert!(guard.are_taskbars_hidden());
        assert!(are_shell_taskbars_hidden());
        assert!(guard.hidden_hwnds().contains(&dummy_raw));

        let deadline = Instant::now() + Duration::from_millis(400);
        let mut hidden = false;
        while Instant::now() < deadline {
            pump();
            if !unsafe { IsWindowVisible(dummy) }.as_bool() {
                hidden = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(hidden, "deferred hide must hide tracked tray HWND on handoff");

        // 3. Idempotent second call returns false without duplicating HWNDs.
        assert!(!guard.hide_taskbars_with_finder(|| vec![dummy_raw], false, false));
        assert_eq!(
            guard
                .hidden_hwnds()
                .iter()
                .filter(|&&h| h == dummy_raw)
                .count(),
            1
        );

        // 4. `restore_now(&self)` restores visibility and prevents any subsequent hide.
        guard.restore_now();
        pump();
        assert!(!guard.are_taskbars_hidden());
        assert!(!are_shell_taskbars_hidden());
        assert!(
            unsafe { IsWindowVisible(dummy) }.as_bool(),
            "restore_now must restore hidden dummy window"
        );
        assert!(!guard.hide_taskbars_with_finder(|| vec![dummy_raw], false, false));

        // 5. `--keep-taskbar` (`hide_taskbar: false`) must never hide on `hide_taskbars_now()`.
        let keep_guard = ExplorerGuard::engage(ExplorerGuardOptions {
            hide_taskbar: false,
            hide_desktop_icons: false,
            defer_taskbar_hide: true,
        })
        .expect("keep-taskbar engage must succeed");
        assert!(!keep_guard.hide_taskbars_now());
        assert!(!keep_guard.are_taskbars_hidden());
    }

    #[test]
    fn spi_setting_change_async_broadcast_is_bounded_and_blocks_workarea_broadcast() {
        use windows::Win32::UI::WindowsAndMessaging::SPI_SETANIMATION;
        const {
            assert!(SETTING_CHANGE_BROADCAST_TIMEOUT_MS <= 80);
            assert!(!is_spi_action_allowed_for_hwnd_broadcast(SPI_SETWORKAREA.0));
            assert!(is_spi_action_allowed_for_hwnd_broadcast(SPI_SETANIMATION.0));
        }
        let start = std::time::Instant::now();
        // SPI_SETWORKAREA must be silently ignored (never broadcast to HWND_BROADCAST).
        broadcast_setting_change_async(SPI_SETWORKAREA.0);
        // Non-WorkArea action (SPI_SETANIMATION) still enqueues non-blocking off-thread.
        broadcast_setting_change_async(SPI_SETANIMATION.0);
        assert!(
            start.elapsed() < std::time::Duration::from_millis(50),
            "broadcast_setting_change_async must enqueue off-thread without blocking caller"
        );
    }

    #[test]
    fn tray_keep_hidden_win_event_proc_filters_non_root_own_process_and_hidden_idle_events() {
        use std::time::{Duration, Instant};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, OBJID_CARET, OBJID_CURSOR, PM_REMOVE, WS_CHILD,
            WS_EX_TOOLWINDOW, WS_POPUP,
        };

        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _state_guard = TEST_STATE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        struct TestCleanup {
            parent: HWND,
        }
        impl Drop for TestCleanup {
            fn drop(&mut self) {
                HID_SHELL_WINDOWS.store(false, Ordering::Release);
                TRAY_GUARD_SKIP_OWN_PROCESS.store(true, Ordering::Release);
                TRAY_GUARD_LOCATION_PID.store(0, Ordering::Release);
                clear_tracked_tray_hwnds();
                unregister_hidden_hwnd(self.parent.0 as isize);
                unsafe {
                    if !self.parent.0.is_null() {
                        let _ = DestroyWindow(self.parent);
                    }
                }
            }
        }

        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let parent = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("shell-win32-tray-win-event-filter-parent"),
                WS_POPUP,
                -32000,
                -32000,
                32,
                32,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW parent")
        };
        let child = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("shell-win32-tray-win-event-filter-child"),
                WS_CHILD,
                0,
                0,
                16,
                16,
                Some(parent),
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW child")
        };
        let _cleanup = TestCleanup { parent };

        let pump = || {
            let mut msg = MSG::default();
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        };

        let parent_raw = parent.0 as isize;
        clear_tracked_tray_hwnds();
        unregister_hidden_hwnd(parent_raw);
        record_tracked_tray_hwnd(parent_raw);
        register_hidden_hwnd(parent_raw);
        HID_SHELL_WINDOWS.store(true, Ordering::Release);
        TRAY_WIN_EVENT_PROMOTE_CALLS.store(0, Ordering::Release);

        // 1. Line-1 filter: `OBJID_CURSOR`, `OBJID_CARET`, child control IDs, and null HWND
        //    short-circuit immediately on line 1 with 0 side effects.
        unsafe {
            let _ = ShowWindow(parent, SW_SHOW);
        }
        pump();
        assert!(unsafe { IsWindowVisible(parent) }.as_bool());
        TRAY_GUARD_SKIP_OWN_PROCESS.store(false, Ordering::Release);
        for (obj, child_id, target_hwnd) in [
            (OBJID_CURSOR.0, CHILDID_SELF as i32, parent),
            (OBJID_CARET.0, CHILDID_SELF as i32, parent),
            (OBJID_WINDOW.0, 1, parent),
            (OBJID_WINDOW.0, -1, parent),
            (OBJID_WINDOW.0, CHILDID_SELF as i32, HWND::default()),
        ] {
            unsafe {
                tray_keep_hidden_win_event_proc(
                    HWINEVENTHOOK::default(),
                    EVENT_OBJECT_SHOW,
                    target_hwnd,
                    obj,
                    child_id,
                    0,
                    0,
                );
            }
        }
        assert!(
            unsafe { IsWindowVisible(parent) }.as_bool(),
            "line-1 rejected events must leave parent untouched"
        );
        assert_eq!(TRAY_WIN_EVENT_PROMOTE_CALLS.load(Ordering::Acquire), 0);

        // 2. Production own-process filter (`TRAY_GUARD_SKIP_OWN_PROCESS == true`):
        //    own-process windows MUST be ignored even if visible and tracked.
        TRAY_GUARD_SKIP_OWN_PROCESS.store(true, Ordering::Release);
        unsafe {
            tray_keep_hidden_win_event_proc(
                HWINEVENTHOOK::default(),
                EVENT_OBJECT_SHOW,
                parent,
                OBJID_WINDOW.0,
                CHILDID_SELF as i32,
                0,
                0,
            );
        }
        pump();
        assert!(
            unsafe { IsWindowVisible(parent) }.as_bool(),
            "own-process window must be filtered when TRAY_GUARD_SKIP_OWN_PROCESS == true"
        );
        assert_eq!(TRAY_WIN_EVENT_PROMOTE_CALLS.load(Ordering::Acquire), 0);

        // 3. Non-root child filter (`GetAncestor(child, GA_ROOT) != child`):
        //    child window events MUST be dropped at entry without re-hiding or promoting Z-order.
        TRAY_GUARD_SKIP_OWN_PROCESS.store(false, Ordering::Release);
        for ev in [
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_REORDER,
        ] {
            unsafe {
                tray_keep_hidden_win_event_proc(
                    HWINEVENTHOOK::default(),
                    ev,
                    child,
                    OBJID_WINDOW.0,
                    CHILDID_SELF as i32,
                    0,
                    0,
                );
            }
        }
        pump();
        assert!(
            unsafe { IsWindowVisible(parent) }.as_bool(),
            "non-root child events must be filtered out at entry"
        );
        assert_eq!(TRAY_WIN_EVENT_PROMOTE_CALLS.load(Ordering::Acquire), 0);

        // 4. Visible root taskbar receiving `EVENT_OBJECT_SHOW` hides once and promotes Z-order once.
        unsafe {
            tray_keep_hidden_win_event_proc(
                HWINEVENTHOOK::default(),
                EVENT_OBJECT_SHOW,
                parent,
                OBJID_WINDOW.0,
                CHILDID_SELF as i32,
                0,
                0,
            );
        }
        let deadline = Instant::now() + Duration::from_millis(300);
        while Instant::now() < deadline && unsafe { IsWindowVisible(parent) }.as_bool() {
            pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!unsafe { IsWindowVisible(parent) }.as_bool());
        assert_eq!(TRAY_WIN_EVENT_PROMOTE_CALLS.load(Ordering::Acquire), 1);

        // 5. Hidden taskbar (`!IsWindowVisible(parent)`) receiving 100 `LOCATIONCHANGE` + 100
        //    `REORDER` events MUST execute 0 Z-order promotions and 0 `register_hidden_hwnd` calls!
        unregister_hidden_hwnd(parent_raw);
        assert!(is_tracked_tray_hwnd(parent_raw));
        for _ in 0..100 {
            unsafe {
                tray_keep_hidden_win_event_proc(
                    HWINEVENTHOOK::default(),
                    EVENT_OBJECT_LOCATIONCHANGE,
                    parent,
                    OBJID_WINDOW.0,
                    CHILDID_SELF as i32,
                    0,
                    0,
                );
                tray_keep_hidden_win_event_proc(
                    HWINEVENTHOOK::default(),
                    EVENT_OBJECT_REORDER,
                    parent,
                    OBJID_WINDOW.0,
                    CHILDID_SELF as i32,
                    0,
                    0,
                );
            }
        }
        assert_eq!(
            TRAY_WIN_EVENT_PROMOTE_CALLS.load(Ordering::Acquire),
            1,
            "hidden taskbar LOCATIONCHANGE / REORDER events must perform 0 proxy Z-order promotions"
        );
        let registered_during_hidden_idle = registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .hidden_hwnds
            .contains(&parent_raw);
        assert!(
            !registered_during_hidden_idle,
            "already-tracked hidden taskbar must not re-lock/re-register RESTORE_REGISTRY on idle events"
        );

        // 6. Untracked non-Explorer root window MUST be rejected by `is_discoverable_explorer_tray_hwnd`
        //    and `resolve_root_tray_target_hwnd` (zero false-positive hiding or Explorer PID rebind).
        clear_tracked_tray_hwnds();
        assert!(!is_discoverable_explorer_tray_hwnd(parent));
        assert_eq!(resolve_root_tray_target_hwnd(parent, EVENT_OBJECT_SHOW), None);
    }

    #[test]
    fn extra_emergency_restore_hooks_deduplicate_survive_panics_and_prevent_reentrancy() {
        let _state_guard = TEST_STATE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        static HOOK_A_CALLS: AtomicUsize = AtomicUsize::new(0);
        static HOOK_B_CALLS: AtomicUsize = AtomicUsize::new(0);
        static REENTRANT_CALLS: AtomicUsize = AtomicUsize::new(0);

        fn hook_a() {
            HOOK_A_CALLS.fetch_add(1, Ordering::AcqRel);
        }
        fn hook_panics() {
            panic!("simulated emergency hook panic");
        }
        fn hook_reentrant() {
            REENTRANT_CALLS.fetch_add(1, Ordering::AcqRel);
            run_extra_emergency_restore_hooks();
        }
        fn hook_b() {
            HOOK_B_CALLS.fetch_add(1, Ordering::AcqRel);
        }

        // Clear any pre-existing slots for deterministic test isolation and clean up on exit.
        struct ClearHooksGuard;
        impl Drop for ClearHooksGuard {
            fn drop(&mut self) {
                for slot in &EXTRA_EMERGENCY_RESTORE_HOOKS {
                    slot.store(0, Ordering::Release);
                }
            }
        }
        let _cleanup = ClearHooksGuard;
        for slot in &EXTRA_EMERGENCY_RESTORE_HOOKS {
            slot.store(0, Ordering::Release);
        }
        HOOK_A_CALLS.store(0, Ordering::Release);
        HOOK_B_CALLS.store(0, Ordering::Release);
        REENTRANT_CALLS.store(0, Ordering::Release);

        // Registering the same hook repeatedly must deduplicate cleanly.
        assert!(register_extra_emergency_restore_hook(hook_a));
        assert!(register_extra_emergency_restore_hook(hook_a));
        assert!(register_extra_emergency_restore_hook(hook_panics));
        assert!(register_extra_emergency_restore_hook(hook_reentrant));
        assert!(register_extra_emergency_restore_hook(hook_b));
        assert!(register_extra_emergency_restore_hook(hook_b));

        emergency_restore_all();
        assert_eq!(HOOK_A_CALLS.load(Ordering::Acquire), 1);
        assert_eq!(REENTRANT_CALLS.load(Ordering::Acquire), 1);
        assert_eq!(
            HOOK_B_CALLS.load(Ordering::Acquire),
            1,
            "a panicking hook must not prevent subsequent hooks from executing"
        );

        // Second invocation runs every registered idempotent hook cleanly again.
        emergency_restore_all();
        assert_eq!(HOOK_A_CALLS.load(Ordering::Acquire), 2);
        assert_eq!(REENTRANT_CALLS.load(Ordering::Acquire), 2);
        assert_eq!(HOOK_B_CALLS.load(Ordering::Acquire), 2);
    }
}
