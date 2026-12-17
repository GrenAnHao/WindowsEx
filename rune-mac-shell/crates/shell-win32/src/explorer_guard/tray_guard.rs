use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_CREATE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, FindWindowExW, GA_ROOT, GetAncestor, GetMessageW, GetShellWindow,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, KillTimer, MSG, OBJID_WINDOW, PM_NOREMOVE,
    PeekMessageW, PostThreadMessageW, SetTimer, TranslateMessage, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP, WM_QUIT, WM_TIMER,
};
use windows::core::{PCWSTR, w};

use crate::{Result, ShellWin32Error};

use super::guard::find_all_tray_hwnds;
use super::tray_cloak::{
    cloak_tray_hwnd_transparent, hide_tray_window_async, is_native_tray_borrowed,
};
use super::workarea::{
    HID_SHELL_WINDOWS, backup_and_enable_native_taskbar_autohide, register_hidden_hwnd,
    restore_original_tray_state,
};

pub(super) static WORKAREA_EPOCH: AtomicU64 = AtomicU64::new(1);
const MAX_TRACKED_TRAYS: usize = 16;
pub(super) static TRACKED_TRAY_HWNDS: [AtomicIsize; MAX_TRACKED_TRAYS] =
    [const { AtomicIsize::new(0) }; MAX_TRACKED_TRAYS];
pub(super) static TRAY_GUARD_THREAD_ID: AtomicU32 = AtomicU32::new(0);
pub(super) static TRAY_GUARD_RUNNING: AtomicBool = AtomicBool::new(false);
pub(super) static TRAY_GUARD_SKIP_OWN_PROCESS: AtomicBool = AtomicBool::new(true);
static FOLLOWUP_TIMER_PENDING: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(super) static TRAY_WIN_EVENT_PROMOTE_CALLS: AtomicUsize = AtomicUsize::new(0);
static LAST_REHIDE_WARN_SECS: AtomicU64 = AtomicU64::new(0);
pub(super) static AUTOHIDE_SETTLED_FAST: AtomicBool = AtomicBool::new(true);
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
        .map_or(0, |d| d.as_secs());
    let prev = LAST_REHIDE_WARN_SECS.load(Ordering::Acquire);
    if (prev == 0 || now_secs.saturating_sub(prev) >= 10)
        && LAST_REHIDE_WARN_SECS
            .compare_exchange(prev, now_secs, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    {
        crate::logger::log_info(format!(
            "explorer_guard re-hid resurfaced native taskbar hwnd=0x{raw_hwnd:x} via {reason}"
        ));
    }
}

pub(crate) fn record_tracked_tray_hwnd(raw: isize) {
    if raw == 0 {
        return;
    }
    for slot in &TRACKED_TRAY_HWNDS {
        let cur = slot.load(Ordering::Acquire);
        if cur == raw
            || (cur == 0 && slot.compare_exchange(0, raw, Ordering::AcqRel, Ordering::Acquire).is_ok())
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

pub(super) fn snapshot_tracked_tray_hwnds() -> Vec<isize> {
    TRACKED_TRAY_HWNDS
        .iter()
        .filter_map(|slot| {
            let raw = slot.load(Ordering::Acquire);
            (raw != 0).then_some(raw)
        })
        .collect()
}

/// Returns `true` when any tracked native Windows taskbar HWND is currently visible (`0`
/// allocations, `0` `EnumWindows` calls).
pub(crate) fn any_tracked_tray_visible() -> bool {
    TRACKED_TRAY_HWNDS.iter().any(|slot| {
        let raw = slot.load(Ordering::Acquire);
        if raw == 0 {
            return false;
        }
        let hwnd = HWND(raw as *mut c_void);
        unsafe { IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool() }
    })
}

pub(crate) fn is_tracked_tray_hwnd(raw: isize) -> bool {
    raw != 0 && TRACKED_TRAY_HWNDS.iter().any(|slot| slot.load(Ordering::Acquire) == raw)
}

#[inline]
fn hwnd_pid(hwnd: HWND) -> u32 {
    if hwnd.0.is_null() {
        return 0;
    }
    let mut pid: u32 = 0;
    unsafe { let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid)); }
    pid
}

#[inline]
pub(crate) fn is_own_process_hwnd(hwnd: HWND) -> bool {
    let pid = hwnd_pid(hwnd);
    pid != 0 && pid == unsafe { GetCurrentProcessId() }
}

/// Returns `true` when `path` refers to Windows' `explorer.exe` shell binary.
pub(crate) fn is_explorer_exe_path(path: &std::path::Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("explorer.exe"))
}

pub(crate) fn is_explorer_exe_hwnd(hwnd: HWND) -> bool {
    let pid = hwnd_pid(hwnd);
    pid != 0
        && pid != unsafe { GetCurrentProcessId() }
        && crate::window_tracker::query_process_exe_and_aumid(pid)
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
    let pid = hwnd_pid(shell_hwnd);
    (pid != 0 && pid != unsafe { GetCurrentProcessId() }).then_some(pid)
}

pub(super) fn is_valid_explorer_tray_hwnd(hwnd: HWND, expected_shell_pid: Option<u32>) -> bool {
    let pid = hwnd_pid(hwnd);
    pid != 0
        && pid != unsafe { GetCurrentProcessId() }
        && expected_shell_pid.is_none_or(|shell_pid| pid == shell_pid)
}

/// Finds Windows Explorer's primary taskbar (`Shell_TrayWnd`), validating Explorer's
/// `GetShellWindow()` PID (with `explorer.exe` binary-name fallback when `GetShellWindow()` PID
/// temporarily diverges) and skipping any `Shell_TrayWnd` proxy window owned by us.
pub fn find_explorer_primary_tray_hwnd() -> Option<HWND> {
    let expected_pid = shell_owner_pid();
    let (mut prev, mut fallback) = (None, None);
    for _ in 0..64 {
        let Ok(h) = (unsafe { FindWindowExW(None, prev, w!("Shell_TrayWnd"), PCWSTR::null()) }) else {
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
    fallback
}

pub(super) fn is_tray_window_class(hwnd: HWND) -> bool {
    !hwnd.0.is_null()
        && matches!(
            crate::window_tracker::read_window_class(hwnd).as_str(),
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        )
}

/// Verifies that an untracked top-level window is a genuine Windows Explorer taskbar
/// (`Shell_TrayWnd` or `Shell_SecondaryTrayWnd` owned by `shell_owner_pid()` or `explorer.exe`),
/// rejecting own-process proxy windows and third-party class-name spoofs.
pub(super) fn is_discoverable_explorer_tray_hwnd(hwnd: HWND) -> bool {
    if !is_tray_window_class(hwnd) {
        return false;
    }
    let pid = hwnd_pid(hwnd);
    if pid == 0 || pid == crate::window_tracker::current_process_id_cached() {
        return false;
    }
    shell_owner_pid().is_some_and(|shell_pid| pid == shell_pid) || is_explorer_exe_hwnd(hwnd)
}

/// Fast root-window target resolution for [`tray_keep_hidden_win_event_proc`] after entry has
/// already verified `GetAncestor(hwnd, GA_ROOT) == hwnd`.
#[inline]
pub(super) fn resolve_root_tray_target_hwnd(hwnd: HWND, _event: u32) -> Option<HWND> {
    (!hwnd.0.is_null())
        .then(|| {
            (is_tracked_tray_hwnd(hwnd.0 as isize) || is_discoverable_explorer_tray_hwnd(hwnd))
                .then_some(hwnd)
        })
        .flatten()
}

/// Resolves a WinEvent target `hwnd` to its owning tracked or Explorer taskbar root window.
#[cfg(test)]
pub(super) fn resolve_tray_target_hwnd(hwnd: HWND, event: u32) -> Option<HWND> {
    resolve_root_tray_target_hwnd(hwnd, event).or_else(|| {
        let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
        (!root.0.is_null() && root != hwnd).then(|| resolve_root_tray_target_hwnd(root, event)).flatten()
    })
}

fn post_tray_guard_msg(msg: u32) -> bool {
    let tid = TRAY_GUARD_THREAD_ID.load(Ordering::Acquire);
    tid != 0 && unsafe { PostThreadMessageW(tid, msg, WPARAM(0), LPARAM(0)) }.is_ok()
}

fn schedule_tray_guard_followup() {
    if FOLLOWUP_TIMER_PENDING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
        && !post_tray_guard_msg(WM_TRAY_GUARD_SCHEDULE_FOLLOWUP)
    {
        FOLLOWUP_TIMER_PENDING.store(false, Ordering::Release);
    }
}

fn track_and_cloak_tray_hwnd(raw: isize, hwnd: HWND) {
    record_tracked_tray_hwnd(raw);
    register_hidden_hwnd(raw);
    let _ = cloak_tray_hwnd_transparent(hwnd);
}

fn notify_rehide_activity() {
    schedule_tray_guard_followup();
    if TRAY_GUARD_SKIP_OWN_PROCESS.load(Ordering::Acquire) {
        if crate::window_tracker::is_effective_drag_active() {
            crate::appbar::schedule_workarea_drift_check_after_ms(220);
        } else {
            crate::appbar::schedule_debounced_workarea_drift_check();
        }
    }
}

fn sync_discovered_trays(reason: &str, always_register_hidden: bool) -> bool {
    let mut rehid_any = false;
    for raw in find_all_tray_hwnds() {
        if raw == 0 {
            continue;
        }
        let hwnd = HWND(raw as *mut c_void);
        if always_register_hidden || !is_tracked_tray_hwnd(raw) {
            track_and_cloak_tray_hwnd(raw, hwnd);
        }
        if unsafe { IsWindow(Some(hwnd)).as_bool() } {
            let _ = cloak_tray_hwnd_transparent(hwnd);
            if unsafe { IsWindowVisible(hwnd).as_bool() } {
                hide_tray_window_async(hwnd);
                log_rehide_throttled(reason, raw);
                rehid_any = true;
            }
        }
    }
    rehid_any
}

fn rehide_tracked_slots(log_reason: Option<&str>, prune_dead: bool) -> (usize, bool) {
    let (mut live_tracked, mut rehid_any) = (0usize, false);
    for slot in &TRACKED_TRAY_HWNDS {
        let raw = slot.load(Ordering::Acquire);
        if raw == 0 {
            continue;
        }
        let hwnd = HWND(raw as *mut c_void);
        if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
            if prune_dead {
                let _ = slot.compare_exchange(raw, 0, Ordering::AcqRel, Ordering::Acquire);
            }
            continue;
        }
        live_tracked += 1;
        if unsafe { IsWindowVisible(hwnd).as_bool() } {
            hide_tray_window_async(hwnd);
            if let Some(reason) = log_reason {
                log_rehide_throttled(reason, raw);
            }
            rehid_any = true;
        }
    }
    (live_tracked, rehid_any)
}

/// Immediately re-hides any visible native Windows taskbar (`Shell_TrayWnd` or
/// `Shell_SecondaryTrayWnd`) while [`ExplorerGuard`] is actively suppressing the native taskbar.
/// Uses non-blocking `ShowWindowAsync(SW_HIDE)` + `SetWindowPos(SWP_HIDEWINDOW | SWP_ASYNCWINDOWPOS)`.
pub(crate) fn rehide_visible_taskbars() {
    if !HID_SHELL_WINDOWS.load(Ordering::Acquire) || is_native_tray_borrowed() {
        return;
    }
    let rehid_discovered = sync_discovered_trays("sweep", true);
    let (_, rehid_tracked) = rehide_tracked_slots(None, false);
    if rehid_discovered || rehid_tracked {
        notify_rehide_activity();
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
    let (live_tracked, mut rehid_any) = rehide_tracked_slots(Some("watchdog"), true);
    if allow_rediscover {
        if live_tracked == 0 {
            rehide_visible_taskbars();
            return;
        }
        if sync_discovered_trays("watchdog_rediscover", false) {
            rehid_any = true;
        }
    }
    if rehid_any {
        crate::tray::promote_active_tray_proxy_zorder();
    }
}

const TRAY_SETTLE_DELAYS_MS: [u32; 4] = [150, 500, 1500, 3500];
const TRAY_FOLLOWUP_DELAY_MS: u32 = 120;
const WM_TRAY_GUARD_SCHEDULE_FOLLOWUP: u32 = WM_APP + 0x202;
const WM_TRAY_GUARD_DISPLAY_CHANGE: u32 = WM_APP + 0x203;

/// Wakes `shell-win32-tray-guard` after a display topology or DPI change so newly spawned
/// `Shell_SecondaryTrayWnd` windows are cloaked immediately and re-swept during settle timers.
pub(crate) fn notify_tray_guard_display_change() {
    if HID_SHELL_WINDOWS.load(Ordering::Acquire) {
        let _ = post_tray_guard_msg(WM_TRAY_GUARD_DISPLAY_CHANGE);
    }
}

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
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        unsafe { tray_keep_hidden_win_event_proc_inner(event, hwnd) };
    }));
}

unsafe fn tray_keep_hidden_win_event_proc_inner(event: u32, hwnd: HWND) {
    if !HID_SHELL_WINDOWS.load(Ordering::Acquire) || is_native_tray_borrowed() {
        return;
    }
    let pid = hwnd_pid(hwnd);
    let current_pid = crate::window_tracker::current_process_id_cached();
    if pid == 0 || (TRAY_GUARD_SKIP_OWN_PROCESS.load(Ordering::Acquire) && pid == current_pid) {
        return;
    }
    if unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
        return;
    }
    if let Some(target) = resolve_root_tray_target_hwnd(hwnd, event) {
        enforce_tray_target_on_win_event(target, event, pid, current_pid);
    }
}

pub(super) fn enforce_tray_target_on_win_event(
    target: HWND,
    _event: u32,
    _pid: u32,
    _current_pid: u32,
) {
    let raw = target.0 as isize;
    if !is_tracked_tray_hwnd(raw) {
        track_and_cloak_tray_hwnd(raw, target);
    }
    if !unsafe { IsWindowVisible(target).as_bool() } {
        return;
    }
    hide_tray_window_async(target);
    log_rehide_throttled("win_event", raw);
    notify_rehide_activity();
    if !crate::window_tracker::is_effective_drag_active() {
        #[cfg(test)]
        TRAY_WIN_EVENT_PROMOTE_CALLS.fetch_add(1, Ordering::AcqRel);
        crate::tray::promote_active_tray_proxy_zorder();
    }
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
        TRAY_GUARD_SKIP_OWN_PROCESS.store(true, Ordering::Release);
        let _ = TRAY_GUARD_THREAD_ID.compare_exchange(
            self.tid,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        TRAY_GUARD_RUNNING.store(false, Ordering::Release);
    }
}

struct TrayGuardRuntime {
    hooks: [HWINEVENTHOOK; 3],
    settle_idx: usize,
    active_timer_id: usize,
    followup_timer_id: usize,
}

fn kill_timer_if_set(timer_id: &mut usize) {
    if *timer_id != 0 {
        unsafe { let _ = KillTimer(None, *timer_id); }
        *timer_id = 0;
    }
}

impl TrayGuardRuntime {
    fn install(skip_own_process: bool, run_startup_settle_timers: bool) -> Self {
        let flags = if skip_own_process {
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS
        } else {
            WINEVENT_OUTOFCONTEXT
        };
        let hook = |ev| unsafe {
            SetWinEventHook(ev, ev, None, Some(tray_keep_hidden_win_event_proc), 0, 0, flags)
        };
        let mut rt = Self {
            hooks: [hook(EVENT_OBJECT_CREATE), hook(EVENT_OBJECT_SHOW), hook(EVENT_OBJECT_UNCLOAKED)],
            settle_idx: 0,
            active_timer_id: 0,
            followup_timer_id: 0,
        };
        if run_startup_settle_timers {
            rt.arm_next_settle_timer();
        }
        rt
    }

    fn arm_next_settle_timer(&mut self) {
        if let Some(&delay) = TRAY_SETTLE_DELAYS_MS.get(self.settle_idx) {
            self.settle_idx += 1;
            self.active_timer_id = unsafe { SetTimer(None, 0, delay, None) };
        }
    }

    fn schedule_followup(&mut self) {
        FOLLOWUP_TIMER_PENDING.store(false, Ordering::Release);
        kill_timer_if_set(&mut self.followup_timer_id);
        self.followup_timer_id = unsafe { SetTimer(None, 0, TRAY_FOLLOWUP_DELAY_MS, None) };
    }

    fn restart_settle_timers(&mut self, run_startup_settle_timers: bool) {
        if run_startup_settle_timers {
            kill_timer_if_set(&mut self.active_timer_id);
            self.settle_idx = 0;
            self.arm_next_settle_timer();
        }
    }

    fn handle_timer(&mut self, timer_id: usize, run_startup_settle_timers: bool) -> bool {
        if self.followup_timer_id != 0 && timer_id == self.followup_timer_id {
            kill_timer_if_set(&mut self.followup_timer_id);
            verify_tracked_taskbars_hidden_fast(run_startup_settle_timers);
            return true;
        }
        if self.active_timer_id != 0 && timer_id == self.active_timer_id {
            kill_timer_if_set(&mut self.active_timer_id);
            rehide_visible_taskbars();
            self.arm_next_settle_timer();
            return true;
        }
        false
    }

    fn cleanup(&mut self) {
        kill_timer_if_set(&mut self.active_timer_id);
        kill_timer_if_set(&mut self.followup_timer_id);
        for hook in self.hooks {
            if !hook.is_invalid() {
                unsafe { let _ = UnhookWinEvent(hook); }
            }
        }
    }
}

fn run_tray_guard_thread(
    skip_own_process: bool,
    run_startup_settle_timers: bool,
    enable_autohide: bool,
    tid_clone: Arc<AtomicU32>,
    stop_clone: Arc<AtomicBool>,
    tx: Option<mpsc::SyncSender<Result<u32>>>,
) {
    let mut autohide_guard = AutohideSettleGuard(enable_autohide);
    let tid = unsafe { GetCurrentThreadId() };
    let mut msg = MSG::default();
    unsafe { let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE); }
    TRAY_GUARD_SKIP_OWN_PROCESS.store(skip_own_process, Ordering::Release);
    tid_clone.store(tid, Ordering::Release);
    TRAY_GUARD_THREAD_ID.store(tid, Ordering::Release);
    TRAY_GUARD_RUNNING.store(true, Ordering::Release);
    let _globals_cleanup = TrayGuardGlobalsCleanup { tid };

    let aborted = || stop_clone.load(Ordering::Acquire) || !HID_SHELL_WINDOWS.load(Ordering::Acquire);
    if aborted() {
        if let Some(ref sender) = tx { let _ = sender.send(Ok(tid)); }
        return;
    }
    let mut runtime = TrayGuardRuntime::install(skip_own_process, run_startup_settle_timers);
    if let Some(sender) = tx { let _ = sender.send(Ok(tid)); }

    if enable_autohide && !aborted() {
        rehide_visible_taskbars();
        backup_and_enable_native_taskbar_autohide();
        if aborted() {
            restore_original_tray_state();
            runtime.cleanup();
            return;
        }
        rehide_visible_taskbars();
    }
    autohide_guard.finish();

    while !stop_clone.load(Ordering::Acquire) && unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        if msg.message == WM_TRAY_GUARD_SCHEDULE_FOLLOWUP {
            runtime.schedule_followup();
        } else if msg.message == WM_TRAY_GUARD_DISPLAY_CHANGE {
            rehide_visible_taskbars();
            runtime.restart_settle_timers(run_startup_settle_timers);
        } else if msg.message != WM_TIMER || !runtime.handle_timer(msg.wParam.0, run_startup_settle_timers) {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    runtime.cleanup();
}

pub(super) struct TaskbarKeepHiddenGuard {
    thread_id: Arc<AtomicU32>,
    stop_flag: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl TaskbarKeepHiddenGuard {
    pub(super) fn start_async(enable_autohide: bool) -> Result<Self> {
        Self::start_impl(true, true, enable_autohide, false)
    }

    #[cfg(test)]
    pub(super) fn start_internal(skip_own_process: bool, run_startup_settle_timers: bool) -> Result<Self> {
        Self::start_impl(skip_own_process, run_startup_settle_timers, false, true)
    }

    fn start_impl(
        skip_own_process: bool,
        run_startup_settle_timers: bool,
        enable_autohide: bool,
        wait_for_ready: bool,
    ) -> Result<Self> {
        let (tx, rx) = match wait_for_ready {
            true => {
                let (t, r) = mpsc::sync_channel::<Result<u32>>(1);
                (Some(t), Some(r))
            }
            false => (None, None),
        };
        let (thread_id, stop_flag) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
        let (tid_clone, stop_clone) = (Arc::clone(&thread_id), Arc::clone(&stop_flag));
        if enable_autohide {
            mark_autohide_settled(false);
        }
        let join_handle = thread::Builder::new()
            .name("shell-win32-tray-guard".into())
            .spawn(move || run_tray_guard_thread(skip_own_process, run_startup_settle_timers, enable_autohide, tid_clone, stop_clone, tx))
            .map_err(|e| {
                if enable_autohide { mark_autohide_settled(true); }
                ShellWin32Error::InvalidState(format!("spawn shell-win32-tray-guard: {e}"))
            })?;

        if let Some(rx) = rx {
            match rx.recv() {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => {
                    let _ = join_handle.join();
                    return Err(err);
                }
                Err(_) => {
                    let _ = join_handle.join();
                    return Err(ShellWin32Error::InvalidState("tray guard thread terminated during startup".into()));
                }
            }
        }
        Ok(Self { thread_id, stop_flag, join_handle: Some(join_handle) })
    }

    pub(super) fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        let mut tid = self.thread_id.load(Ordering::Acquire);
        if tid == 0 && let Some(ref handle) = self.join_handle {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
            while !handle.is_finished() && std::time::Instant::now() < deadline {
                tid = self.thread_id.load(Ordering::Acquire);
                if tid != 0 { break; }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        if tid != 0 {
            unsafe { let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0)); }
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

