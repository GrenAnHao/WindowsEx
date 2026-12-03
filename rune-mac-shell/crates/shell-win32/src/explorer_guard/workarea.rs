use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, Once, OnceLock};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
};
use windows::Win32::System::Memory::{
    SETPROCESSWORKINGSETSIZEEX_FLAGS, SetProcessWorkingSetSizeEx,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_REMOVE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetShellWindow, GetWindowLongPtrW,
    GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId, HWND_BROADCAST, IsIconic,
    IsWindow, IsWindowVisible, IsZoomed, PostThreadMessageW, SMTO_ABORTIFHUNG,
    SMTO_NOTIMEOUTIFNOTHUNG, SPI_GETWORKAREA, SPI_SETWORKAREA, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SendMessageTimeoutW, SendNotifyMessageW, SetWindowPlacement, SetWindowPos, ShowWindow,
    SystemParametersInfoW, WINDOWPLACEMENT, WM_QUIT, WM_SETTINGCHANGE, WS_CAPTION,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::BOOL;

use crate::utf16_slice_to_string;

use super::guard::find_all_tray_hwnds;
use super::tray_guard::{
    TRAY_GUARD_THREAD_ID, WORKAREA_EPOCH, clear_tracked_tray_hwnds,
    find_explorer_primary_tray_hwnd, mark_autohide_settled,
};

#[derive(Default)]
pub(super) struct RestoreRegistry {
    pub(super) hidden_hwnds: Vec<isize>,
    pub(super) registered_appbars: Vec<isize>,
    pub(super) original_workarea: Option<RECT>,
    pub(super) original_monitor_workareas: HashMap<isize, RECT>,
    pub(super) original_monitor_rects: HashMap<isize, RECT>,
    pub(super) workarea_modified: bool,
    pub(super) original_tray_state: Option<usize>,
    pub(super) tray_state_modified: bool,
}

pub(super) static RESTORE_REGISTRY: OnceLock<Mutex<RestoreRegistry>> = OnceLock::new();
pub(super) static HOOKS_INSTALLED: Once = Once::new();
pub(super) static HID_SHELL_WINDOWS: AtomicBool = AtomicBool::new(false);
pub(super) static WORKAREA_UPDATE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

pub(super) struct WorkAreaReentrancyGuard;

impl WorkAreaReentrancyGuard {
    pub(super) fn try_enter() -> Option<Self> {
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

pub(super) fn registry() -> &'static Mutex<RestoreRegistry> {
    RESTORE_REGISTRY.get_or_init(|| Mutex::new(RestoreRegistry::default()))
}

pub(super) fn push_unique(vec: &mut Vec<isize>, hwnd: isize) {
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
pub(super) static EXTRA_EMERGENCY_RESTORE_HOOKS: [AtomicUsize; MAX_EXTRA_EMERGENCY_RESTORE_HOOKS] =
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

pub(super) fn run_extra_emergency_restore_hooks() {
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
pub(super) fn backup_and_enable_native_taskbar_autohide() {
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

pub(super) fn restore_single_hwnd(raw: isize) {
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

pub(super) fn remove_single_appbar(raw: isize) {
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

pub(super) unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> BOOL {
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

