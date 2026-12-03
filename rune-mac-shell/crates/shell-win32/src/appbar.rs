//! Top MenuBar System AppBar (`MenuBarAppBar`).
//!
//! Reserves a top-edge DPI-scaled AppBar (default `28 DIP`) across **every** attached display
//! monitor via per-monitor `SHAppBarMessage(ABM_NEW -> ABM_QUERYPOS -> ABM_SETPOS)` with `ABE_TOP`
//! plus dual-insurance per-monitor `SPI_SETWORKAREA` + immediate `GetMonitorInfoW` read-back
//! verification, so maximized Windows applications dock cleanly below the macOS-style MenuBar on
//! primary AND secondary displays (including negative-X left monitors and vertically stacked lower
//! monitors) without overlap.
//!
//! Handles `ABN_POSCHANGED`, `WM_SETTINGCHANGE(SPI_SETWORKAREA)`, and `WM_DISPLAYCHANGE`
//! automatically with self-update suppression, and registers every AppBar HWND (primary + all
//! secondary displays) with [`crate::explorer_guard::register_appbar_hwnd`] so panic / Ctrl+C /
//! escape hotkey ALWAYS executes `ABM_REMOVE` for every monitor.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{
    ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABN_POSCHANGED, APPBARDATA,
    DefSubclassProc, QUNS_RUNNING_D3D_FULL_SCREEN, RemoveWindowSubclass, SHAppBarMessage,
    SHQueryUserNotificationState, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW,
    GWL_EXSTYLE, GWL_STYLE, GWLP_USERDATA, GetClassNameW, GetForegroundWindow, GetMessageW,
    GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId, IsIconic,
    IsWindow, IsWindowVisible, IsZoomed, KillTimer, MSG, PostMessageW, PostQuitMessage,
    RegisterClassExW, SMTO_ABORTIFHUNG, SMTO_NORMAL, SPI_SETWORKAREA, SW_HIDE, SW_SHOWMAXIMIZED,
    SW_SHOWNOACTIVATE, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW, SetTimer,
    SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, ShowWindow, ShowWindowAsync,
    SystemParametersInfoW, TranslateMessage, WINDOWPLACEMENT, WM_CLOSE, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_NCDESTROY, WM_PAINT, WM_SETTINGCHANGE, WM_TIMER, WM_USER,
    WNDCLASSEXW, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
    WS_THICKFRAME,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::explorer_guard::{
    are_shell_taskbars_hidden, capture_original_workarea_once, compute_menubar_height_px_for_scale,
    compute_monitor_menubar_work_rect, enforce_all_monitors_menubar_workarea_verified,
    evaluate_monitor_workarea_drift, find_all_tray_hwnds, guard_workarea_against_reset,
    is_workarea_update_in_progress, mark_workarea_modified, query_monitor_workarea,
    refresh_original_workarea_for_display_change, register_appbar_hwnd, register_hidden_hwnd,
    rehide_visible_taskbars, restore_all_original_workareas, unregister_appbar_hwnd,
};
use crate::monitor_topology::MonitorTopology;
use crate::{Result, ShellWin32Error};

/// Default macOS MenuBar logical height in DIPs.
pub const DEFAULT_MENUBAR_HEIGHT_DIP: u32 = 28;

/// Cooldown window suppressing self-echoed `ABN_POSCHANGED` bursts after `ABM_SETPOS` or
/// `SPI_SETWORKAREA` so Explorer and our top MenuBar AppBar can never enter an oscillation loop.
const ABN_POSCHANGED_COOLDOWN: Duration = Duration::from_millis(500);
/// Anti-spin burst window capping immediate `TopResetBySystem` rewrites per second.
const TOP_RESET_BURST_WINDOW: Duration = Duration::from_secs(1);
const MAX_IMMEDIATE_TOP_RESET_REWRITES_PER_WINDOW: u32 = 4;
/// One-shot post-settle verification timer fired after cooldown to catch any delayed Explorer
/// taskbar work-area re-clamp and immediately re-lock all monitors' `rcWork`.
const VERIFY_WORKAREA_TIMER_ID: usize = 0xAB01;
const VERIFY_WORKAREA_DELAY_MS: u32 = 650;

const WM_APPBAR_CALLBACK: u32 = WM_USER + 0x101;
const WM_APPBAR_REPOSITION: u32 = WM_USER + 0x102;

static ACTIVE_APPBAR_HWND: AtomicIsize = AtomicIsize::new(0);

/// Pure policy returning `true` ONLY when `SHAppBarMessage(ABM_QUERYPOS / ABM_SETPOS)` should
/// be used for a monitor:
/// - **Secondary monitors (`!is_primary`)**: ALWAYS `false` (calling `ABM_SETPOS` on secondary
///   monitors when native taskbars are hidden causes `explorer.exe` to asynchronously wipe
///   negative-X / stacked secondary `rcWork.top` back to `rcMonitor.top`).
/// - **Primary monitor with hidden native taskbars (`native_taskbars_hidden == true`)**: `false`
///   (govern ALL displays exclusively via kernel-level `SPI_SETWORKAREA` under `PER_MONITOR_AWARE_V2`).
/// - **Primary monitor with visible native taskbar (`--keep-taskbar`)**: `true`.
#[inline]
pub const fn should_register_abm_appbar_for_monitor(
    is_primary: bool,
    native_taskbars_hidden: bool,
) -> bool {
    is_primary && !native_taskbars_hidden
}

/// Physical & logical geometry reserved by the top MenuBar AppBar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppBarRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub dpi: u32,
    pub height_dip: u32,
}

impl AppBarRect {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn scale_factor(&self) -> f32 {
        (self.dpi as f32) / 96.0
    }
}

/// Pure DPI-scaling geometry computation for a top-edge AppBar.
pub fn compute_top_appbar_rect(
    monitor_left: i32,
    monitor_top: i32,
    monitor_right: i32,
    height_dip: u32,
    dpi_y: u32,
) -> AppBarRect {
    let effective_dpi = if dpi_y == 0 { 96 } else { dpi_y };
    let height_px = ((height_dip as f32) * (effective_dpi as f32) / 96.0)
        .round()
        .max(1.0) as i32;
    AppBarRect {
        left: monitor_left,
        top: monitor_top,
        right: monitor_right,
        bottom: monitor_top + height_px,
        dpi: effective_dpi,
        height_dip,
    }
}

/// Pure computation of ANY monitor's WorkArea rectangle reserved strictly for its top MenuBar
/// (`left = monitor.left`, `top = monitor.top + menubar_height_phys`, `right = monitor.right`,
/// `bottom = monitor.bottom`), preserving negative `left` and positive stacked `top` origins.
pub fn compute_monitor_workarea_rect(
    monitor: RECT,
    menubar_height_dip: u32,
    dpi_y: u32,
) -> RECT {
    let top_bar = compute_top_appbar_rect(
        monitor.left,
        monitor.top,
        monitor.right,
        menubar_height_dip,
        dpi_y,
    );
    RECT {
        left: monitor.left,
        top: top_bar.bottom.min(monitor.bottom.saturating_sub(1)),
        right: monitor.right,
        bottom: monitor.bottom,
    }
}

/// Pure computation of the primary monitor WorkArea rectangle reserved strictly for the top
/// MenuBar (`top = monitor.top + menubar_height_phys`, `bottom = monitor.bottom`).
///
/// The bottom Dock MUST NEVER claim system WorkArea or push maximized windows upward by even 1px.
pub fn compute_primary_workarea_rect(
    monitor: RECT,
    menubar_height_dip: u32,
    dpi_y: u32,
) -> RECT {
    compute_monitor_workarea_rect(monitor, menubar_height_dip, dpi_y)
}

/// Verifies that an `SHAppBarMessage(ABM_QUERYPOS)` output rectangle remained strictly within
/// `target_monitor` (preventing Explorer from redirecting an interior stacked-monitor AppBar
/// onto the primary monitor and double-deducting the primary top edge).
#[inline]
pub fn is_appbar_query_rect_on_target_monitor(queried: RECT, target_monitor: RECT) -> bool {
    queried.right > queried.left
        && queried.bottom > queried.top
        && queried.left >= target_monitor.left
        && queried.right <= target_monitor.right
        && queried.top >= target_monitor.top
        && queried.top < target_monitor.bottom
}

/// Multi-monitor anti-reset decision evaluated on `WM_SETTINGCHANGE(SPI_SETWORKAREA)` and
/// `ABN_POSCHANGED` callbacks across all attached non-fullscreen displays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkAreaGuardAction {
    /// Suppressed (self-update in progress, all monitors aligned, or inside cooldown/burst cap).
    NoOp,
    /// Re-apply verified `SPI_SETWORKAREA` on drifted non-fullscreen monitors without re-running
    /// `ABM_SETPOS` (prevents taskbar ping-pong while immediately repairing Explorer resets).
    RewriteWorkAreaOnly,
    /// Display topology / resolution / DPI changed: re-sync all per-monitor AppBars + `rcWork`.
    FullRepositionAll,
}

/// Pure multi-monitor anti-reset guard policy combining self-update suppression, topology change
/// detection, immediate repair on `TopResetBySystem` (`rcWork.top < mon.top + menubar_px`), and
/// oscillation cooldown on bottom/side drift.
pub fn decide_workarea_guard_action(
    topology_changed: bool,
    any_top_reset: bool,
    any_other_drift: bool,
    update_in_progress: bool,
    elapsed_since_last_apply: Option<Duration>,
    top_reset_burst_exceeded: bool,
) -> WorkAreaGuardAction {
    if update_in_progress {
        return WorkAreaGuardAction::NoOp;
    }
    if topology_changed {
        return WorkAreaGuardAction::FullRepositionAll;
    }
    if any_top_reset {
        return if top_reset_burst_exceeded {
            WorkAreaGuardAction::NoOp
        } else {
            WorkAreaGuardAction::RewriteWorkAreaOnly
        };
    }
    if any_other_drift {
        if elapsed_since_last_apply.is_some_and(|e| e < ABN_POSCHANGED_COOLDOWN) {
            return WorkAreaGuardAction::NoOp;
        }
        return WorkAreaGuardAction::RewriteWorkAreaOnly;
    }
    WorkAreaGuardAction::NoOp
}

/// Anti-oscillation decision for `ABN_POSCHANGED` callbacks on the top MenuBar AppBar.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AbnAction {
    /// Monitor/DPI unchanged and WorkArea already matches (or within echo cooldown): do nothing.
    NoOp,
    /// Monitor/DPI unchanged, cooldown expired, and WorkArea drifted: re-assert `SPI_SETWORKAREA`
    /// once WITHOUT calling `ABM_SETPOS` (which would cause Explorer's hidden taskbar to re-claim
    /// the bottom 48 DIP and bounce maximized windows).
    EnforceWorkAreaOnly,
    /// Monitor bounds or DPI changed: re-query `ABM_QUERYPOS`/`ABM_SETPOS` for `ABE_TOP` and
    /// enforce the updated primary WorkArea.
    FullReposition,
}

#[cfg(test)]
pub(crate) fn decide_abn_poschanged_action(
    last_applied_monitor: Option<(RECT, u32)>,
    current_monitor: (RECT, u32),
    current_workarea: Option<RECT>,
    desired_workarea: RECT,
    elapsed_since_last_apply: Option<Duration>,
) -> AbnAction {
    if last_applied_monitor != Some(current_monitor) {
        return AbnAction::FullReposition;
    }
    if current_workarea == Some(desired_workarea) {
        return AbnAction::NoOp;
    }
    if elapsed_since_last_apply.is_some_and(|e| e < ABN_POSCHANGED_COOLDOWN) {
        return AbnAction::NoOp;
    }
    AbnAction::EnforceWorkAreaOnly
}

type GeometryCallback = Arc<dyn Fn(AppBarRect) + Send + Sync>;

#[derive(Default, Clone)]
struct AppBarAppliedState {
    last_applied_monitors: Vec<(isize, RECT, u32)>,
    last_applied_at: Option<Instant>,
}

struct AppBarWindowState {
    height_dip: u32,
    shared_rect: Arc<RwLock<AppBarRect>>,
    shared_all_rects: Arc<RwLock<Vec<(isize, AppBarRect)>>>,
    shared_all_hwnds: Arc<RwLock<Vec<isize>>>,
    on_change: Option<GeometryCallback>,
    reposition_pending: Arc<AtomicBool>,
    registered: AtomicBool,
    in_apply: AtomicBool,
    applied: RefCell<AppBarAppliedState>,
    top_reset_burst: RefCell<(Option<Instant>, u32)>,
}

struct AppBarApplyGuard<'a>(&'a AtomicBool);

impl Drop for AppBarApplyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

unsafe fn store_appbar_state(hwnd: HWND, state: Rc<AppBarWindowState>) {
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(state) as isize);
    }
}

unsafe fn borrow_appbar_state(hwnd: HWND) -> Option<Rc<AppBarWindowState>> {
    if hwnd.0.is_null() {
        return None;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const AppBarWindowState };
    if ptr.is_null() {
        return None;
    }
    unsafe {
        Rc::increment_strong_count(ptr);
        Some(Rc::from_raw(ptr))
    }
}

unsafe fn take_appbar_state(hwnd: HWND) -> Option<Rc<AppBarWindowState>> {
    if hwnd.0.is_null() {
        return None;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const AppBarWindowState };
    if ptr.is_null() {
        return None;
    }
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        Some(Rc::from_raw(ptr))
    }
}

fn invoke_appbar_callback(cb: &GeometryCallback, rect: AppBarRect) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cb(rect)));
}

/// Live multi-monitor top-edge Windows AppBar manager backed by a dedicated lightweight Win32
/// message loop thread that maintains per-display top AppBar reservations across ALL attached
/// monitors, enforces dual-insurance verified `SPI_SETWORKAREA`, and responds automatically to
/// `ABN_POSCHANGED`, `WM_SETTINGCHANGE(SPI_SETWORKAREA)`, and `WM_DISPLAYCHANGE`.
pub struct MenuBarAppBar {
    hwnd: isize,
    shared_rect: Arc<RwLock<AppBarRect>>,
    shared_all_rects: Arc<RwLock<Vec<(isize, AppBarRect)>>>,
    shared_all_hwnds: Arc<RwLock<Vec<isize>>>,
    reposition_pending: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl MenuBarAppBar {
    /// Registers top-edge AppBars across all attached monitors with the specified logical height
    /// in DIPs (e.g. `28`).
    pub fn register(height_dip: u32) -> Result<Self> {
        Self::register_internal(height_dip, None)
    }

    /// Registers top-edge AppBars across all attached monitors and invokes `on_change` whenever
    /// `ABN_POSCHANGED` or `WM_DISPLAYCHANGE` updates primary reserved screen geometry.
    pub fn register_with_callback<F>(height_dip: u32, on_change: F) -> Result<Self>
    where
        F: Fn(AppBarRect) + Send + Sync + 'static,
    {
        Self::register_internal(height_dip, Some(Arc::new(on_change)))
    }

    fn register_internal(height_dip: u32, on_change: Option<GeometryCallback>) -> Result<Self> {
        let initial_rect = AppBarRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
            dpi: 96,
            height_dip,
        };
        let shared_rect = Arc::new(RwLock::new(initial_rect));
        let shared_clone = Arc::clone(&shared_rect);
        let shared_all_rects = Arc::new(RwLock::new(Vec::new()));
        let shared_all_rects_clone = Arc::clone(&shared_all_rects);
        let shared_all_hwnds = Arc::new(RwLock::new(Vec::new()));
        let shared_all_hwnds_clone = Arc::clone(&shared_all_hwnds);
        let reposition_pending = Arc::new(AtomicBool::new(false));
        let pending_clone = Arc::clone(&reposition_pending);
        let (tx, rx) = mpsc::sync_channel::<Result<isize>>(1);

        let join_handle = thread::Builder::new()
            .name("shell-win32-appbar".into())
            .spawn(move || {
                run_appbar_thread(
                    height_dip,
                    shared_clone,
                    shared_all_rects_clone,
                    shared_all_hwnds_clone,
                    on_change,
                    pending_clone,
                    tx,
                );
            })
            .map_err(|e| ShellWin32Error::InvalidState(format!("spawn appbar thread: {e}")))?;

        match rx.recv() {
            Ok(Ok(hwnd)) => Ok(Self {
                hwnd,
                shared_rect,
                shared_all_rects,
                shared_all_hwnds,
                reposition_pending,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(ShellWin32Error::InvalidState(
                    "appbar thread terminated before registration".into(),
                ))
            }
        }
    }

    /// Returns the currently reserved physical/logical primary AppBar rectangle.
    pub fn rect(&self) -> AppBarRect {
        *self.shared_rect.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Returns reserved top-edge [`AppBarRect`] entries `(hmonitor, rect)` across ALL attached displays.
    pub fn monitor_rects(&self) -> Vec<(isize, AppBarRect)> {
        self.shared_all_rects
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns the primary internal AppBar host `HWND`.
    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    /// Returns all active AppBar host `HWND`s (primary + every secondary monitor AppBar).
    pub fn all_hwnds(&self) -> Vec<isize> {
        self.shared_all_hwnds
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Requests the AppBar thread to re-query and re-assert top-edge positions and verified
    /// `SPI_SETWORKAREA` across ALL attached monitors (coalesced).
    pub fn reposition(&self) {
        if self.hwnd != 0
            && self
                .reposition_pending
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            let posted = unsafe {
                PostMessageW(
                    Some(HWND(self.hwnd as *mut c_void)),
                    WM_APPBAR_REPOSITION,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
            if posted.is_err() {
                self.reposition_pending.store(false, Ordering::Release);
            }
        }
    }

    /// Explicit alias for [`Self::reposition`] synchronizing all attached monitors' AppBars and
    /// `rcWork` reservations.
    pub fn reposition_all(&self) {
        self.reposition();
    }
}

impl Drop for MenuBarAppBar {
    fn drop(&mut self) {
        let extra_hwnds = self.all_hwnds();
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
        // Belt-and-suspenders removal across primary + all secondary HWNDs in case thread exited unexpectedly.
        for raw in extra_hwnds {
            if raw != 0 {
                unregister_appbar_hwnd(raw);
            }
        }
        if self.hwnd != 0 {
            let _ = ACTIVE_APPBAR_HWND.compare_exchange(
                self.hwnd,
                0,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            unregister_appbar_hwnd(self.hwnd);
        }
        // Only restore WorkAreas immediately when native taskbars were NOT hidden (`--keep-taskbar`).
        // Otherwise `ExplorerGuard::restore` restores `ABM_SETSTATE` -> `SW_SHOW` -> all `rcWork` in exact order.
        if !are_shell_taskbars_hidden() {
            let _ = restore_all_original_workareas(true);
        }
    }
}

fn send_abm_remove_with<R>(hwnd: HWND, abm_remove: R)
where
    R: FnOnce(&mut APPBARDATA),
{
    if hwnd.0.is_null() {
        return;
    }
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    abm_remove(&mut abd);
}

/// Unregisters `hwnd` from `ExplorerGuard`, clears `GWLP_USERDATA` **before** calling
/// `SHAppBarMessage(ABM_REMOVE)` or `DestroyWindow(hwnd)` so `appbar_wnd_proc`'s synchronous
/// re-entrant / `WM_NCDESTROY` handlers see null and never alias or double-free, and drops the
/// reclaimed `Rc<AppBarWindowState>` once.
unsafe fn destroy_appbar_hwnd_and_reclaim_state_with<R>(hwnd: HWND, abm_remove: R)
where
    R: FnOnce(&mut APPBARDATA),
{
    let raw_hwnd = hwnd.0 as isize;
    if raw_hwnd != 0 {
        let _ = ACTIVE_APPBAR_HWND.compare_exchange(
            raw_hwnd,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        unregister_appbar_hwnd(raw_hwnd);
    }
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    unsafe {
        let _ = KillTimer(Some(hwnd), VERIFY_WORKAREA_TIMER_ID);
    }
    let reclaimed = unsafe { take_appbar_state(hwnd) };
    if let Some(ref state) = reclaimed {
        state
            .shared_all_rects
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        state
            .shared_all_hwnds
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        if state.registered.swap(false, Ordering::AcqRel) {
            send_abm_remove_with(hwnd, abm_remove);
        }
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    drop(reclaimed);
}

unsafe fn destroy_appbar_hwnd_and_reclaim_state(hwnd: HWND) {
    unsafe {
        destroy_appbar_hwnd_and_reclaim_state_with(hwnd, |abd| {
            let _ = SHAppBarMessage(ABM_REMOVE, abd);
        });
    }
}

fn run_appbar_thread(
    height_dip: u32,
    shared_rect: Arc<RwLock<AppBarRect>>,
    shared_all_rects: Arc<RwLock<Vec<(isize, AppBarRect)>>>,
    shared_all_hwnds: Arc<RwLock<Vec<isize>>>,
    on_change: Option<GeometryCallback>,
    reposition_pending: Arc<AtomicBool>,
    tx: mpsc::SyncSender<Result<isize>>,
) {
    run_appbar_thread_impl(
        height_dip,
        shared_rect,
        shared_all_rects,
        shared_all_hwnds,
        on_change,
        reposition_pending,
        tx,
        |abd| unsafe { SHAppBarMessage(ABM_NEW, abd) != 0 },
        |abd| unsafe {
            let _ = SHAppBarMessage(ABM_REMOVE, abd);
        },
    );
}

#[cfg(test)]
fn run_appbar_thread_with_abm_new<F>(
    height_dip: u32,
    shared_rect: Arc<RwLock<AppBarRect>>,
    on_change: Option<GeometryCallback>,
    reposition_pending: Arc<AtomicBool>,
    tx: mpsc::SyncSender<Result<isize>>,
    abm_new: F,
) where
    F: FnOnce(&mut APPBARDATA) -> bool,
{
    run_appbar_thread_with_abm_ops(
        height_dip,
        shared_rect,
        on_change,
        reposition_pending,
        tx,
        abm_new,
        |abd| unsafe {
            let _ = SHAppBarMessage(ABM_REMOVE, abd);
        },
    );
}

#[cfg(test)]
fn run_appbar_thread_with_abm_ops<F, R>(
    height_dip: u32,
    shared_rect: Arc<RwLock<AppBarRect>>,
    on_change: Option<GeometryCallback>,
    reposition_pending: Arc<AtomicBool>,
    tx: mpsc::SyncSender<Result<isize>>,
    abm_new: F,
    abm_remove: R,
) where
    F: FnOnce(&mut APPBARDATA) -> bool,
    R: FnOnce(&mut APPBARDATA),
{
    run_appbar_thread_impl(
        height_dip,
        shared_rect,
        Arc::new(RwLock::new(Vec::new())),
        Arc::new(RwLock::new(Vec::new())),
        on_change,
        reposition_pending,
        tx,
        abm_new,
        abm_remove,
    );
}

#[allow(clippy::too_many_arguments)]
fn run_appbar_thread_impl<F, R>(
    height_dip: u32,
    shared_rect: Arc<RwLock<AppBarRect>>,
    shared_all_rects: Arc<RwLock<Vec<(isize, AppBarRect)>>>,
    shared_all_hwnds: Arc<RwLock<Vec<isize>>>,
    on_change: Option<GeometryCallback>,
    reposition_pending: Arc<AtomicBool>,
    tx: mpsc::SyncSender<Result<isize>>,
    abm_new: F,
    abm_remove: R,
) where
    F: FnOnce(&mut APPBARDATA) -> bool,
    R: FnOnce(&mut APPBARDATA),
{
    let class_name = w!("RuneMacShellAppBarHost");
    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };

    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(appbar_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }

    let hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("RuneMacShellMenuBarAppBar"),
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
            let _ = tx.send(Err(ShellWin32Error::win32("CreateWindowExW(AppBar)", e)));
            return;
        }
    };

    let state = Rc::new(AppBarWindowState {
        height_dip,
        shared_rect,
        shared_all_rects,
        shared_all_hwnds,
        on_change,
        reposition_pending,
        registered: AtomicBool::new(false),
        in_apply: AtomicBool::new(false),
        applied: RefCell::new(AppBarAppliedState::default()),
        top_reset_burst: RefCell::new((None, 0)),
    });
    unsafe {
        store_appbar_state(hwnd, state);
    }

    // Capture original work area and register with ExplorerGuard's global emergency registry
    // BEFORE ABM_NEW modifies desktop geometry.
    let _ = capture_original_workarea_once();
    let raw_hwnd = hwnd.0 as isize;
    register_appbar_hwnd(raw_hwnd);

    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: WM_APPBAR_CALLBACK,
        ..Default::default()
    };

    let ok = abm_new(&mut abd);
    if !ok {
        unsafe {
            destroy_appbar_hwnd_and_reclaim_state_with(hwnd, abm_remove);
        }
        let _ = tx.send(Err(ShellWin32Error::InvalidState(
            "SHAppBarMessage(ABM_NEW) returned 0".into(),
        )));
        return;
    }

    let live_state = unsafe { borrow_appbar_state(hwnd) };
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() || live_state.is_none() {
        drop(live_state);
        unsafe {
            if let Some(st) = take_appbar_state(hwnd) {
                st.registered.store(false, Ordering::Release);
            }
            // `abm_new` reported success, so roll back Explorer's AppBar table entry even if
            // `hwnd` died or `GWLP_USERDATA` was cleared re-entrantly during `abm_new`.
            send_abm_remove_with(hwnd, abm_remove);
            destroy_appbar_hwnd_and_reclaim_state_with(hwnd, |_| {});
        }
        let _ = tx.send(Err(ShellWin32Error::InvalidState(
            "AppBar HWND destroyed during SHAppBarMessage(ABM_NEW)".into(),
        )));
        return;
    }

    if let Some(live_state) = live_state {
        live_state.registered.store(true, Ordering::Release);
        ACTIVE_APPBAR_HWND.store(raw_hwnd, Ordering::Release);
        unsafe {
            apply_top_appbar_position(hwnd, &live_state, false);
        }
        // Drop stack strong count before blocking in `GetMessageW` so `GWLP_USERDATA` holds the
        // sole steady-state `Rc<AppBarWindowState>`.
        drop(live_state);
    }

    let _ = tx.send(Ok(raw_hwnd));

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Fallback cleanup if the message loop exited via `WM_QUIT` before `DestroyWindow(hwnd)` ran
    // `WM_NCDESTROY`.
    unsafe {
        destroy_appbar_hwnd_and_reclaim_state(hwnd);
    }
}

unsafe fn query_primary_monitor_and_dpi(hwnd: HWND) -> (RECT, u32) {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let rc = if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        mi.rcMonitor
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };

    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    let dpi = if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
        && dpi_y > 0
    {
        dpi_y
    } else {
        let win_dpi = unsafe { GetDpiForWindow(hwnd) };
        if win_dpi > 0 { win_dpi } else { 96 }
    };

    (rc, dpi)
}

fn query_visible_bottom_taskbar_top(mon_rc: &RECT) -> Option<i32> {
    let tray = crate::explorer_guard::find_explorer_primary_tray_hwnd()?;
    if !unsafe { IsWindowVisible(tray) }.as_bool() {
        return None;
    }
    let mut tray_rc = RECT::default();
    if unsafe { GetWindowRect(tray, &mut tray_rc) }.is_err() {
        return None;
    }
    let mon_mid_y = mon_rc.top + (mon_rc.bottom - mon_rc.top) / 2;
    if tray_rc.top > mon_mid_y
        && tray_rc.top < mon_rc.bottom
        && tray_rc.bottom >= mon_rc.bottom - 4
        && tray_rc.right > mon_rc.left
        && tray_rc.left < mon_rc.right
    {
        Some(tray_rc.top)
    } else {
        None
    }
}

fn topology_monitor_signatures(topology: &MonitorTopology) -> Vec<(isize, RECT, u32)> {
    topology
        .monitors()
        .iter()
        .map(|m| {
            let (l, t, r, b) = m.metrics.monitor_rect_px();
            let dpi = if m.metrics.dpi == 0 { 96 } else { m.metrics.dpi };
            (
                m.hmonitor,
                RECT {
                    left: l,
                    top: t,
                    right: r,
                    bottom: b,
                },
                dpi,
            )
        })
        .collect()
}

unsafe fn apply_top_appbar_position(hwnd: HWND, state: &AppBarWindowState, notify: bool) {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    if !state.registered.load(Ordering::Acquire) || state.in_apply.swap(true, Ordering::AcqRel) {
        return;
    }
    let _apply_guard = AppBarApplyGuard(&state.in_apply);

    let _ = capture_original_workarea_once();
    let topology = MonitorTopology::enumerate_live();
    let (primary_hmon, mon_rc, dpi) = if let Some(p) = topology.primary() {
        let (l, t, r, b) = p.metrics.monitor_rect_px();
        let d = if p.metrics.dpi == 0 { 96 } else { p.metrics.dpi };
        (
            p.hmonitor,
            RECT {
                left: l,
                top: t,
                right: r,
                bottom: b,
            },
            d,
        )
    } else {
        let (rc, d) = unsafe { query_primary_monitor_and_dpi(hwnd) };
        (0, rc, d)
    };
    let desired = compute_top_appbar_rect(
        mon_rc.left,
        mon_rc.top,
        mon_rc.right,
        state.height_dip,
        dpi,
    );
    let desired_height_px = desired.height();

    // NEVER register or call `SHAppBarMessage(ABM_SETPOS)` on secondary monitors (nor on primary
    // when native Windows taskbars are hidden), because Explorer's hidden taskbar AppBar engine
    // asynchronously resets negative-X / stacked secondary monitors' `rcWork.top` back to
    // `rcMonitor.top`. All displays are governed directly via kernel-level `SPI_SETWORKAREA`.
    if should_register_abm_appbar_for_monitor(true, are_shell_taskbars_hidden()) {
        let mut abd = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            uCallbackMessage: WM_APPBAR_CALLBACK,
            uEdge: ABE_TOP,
            rc: RECT {
                left: desired.left,
                top: desired.top,
                right: desired.right,
                bottom: desired.bottom,
            },
            ..Default::default()
        };

        unsafe {
            let _ = SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            // Per Win32 AppBar spec, re-assert desired thickness from the adjusted top edge.
            abd.rc.bottom = abd.rc.top.saturating_add(desired_height_px);
            let _ = SHAppBarMessage(ABM_SETPOS, &mut abd);
        }
        mark_workarea_modified();

        // Abort immediately if `WM_CLOSE` / `DestroyWindow` ran re-entrantly during `SHAppBarMessage`.
        if !state.registered.load(Ordering::Acquire) || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return;
        }
    }

    // Kernel-level per-monitor `SPI_SETWORKAREA` + `GetMonitorInfoW` top/bottom read-back
    // verification + MenuBar clearance enforcement across ALL monitors (ZERO `HWND_BROADCAST`).
    let _ = enforce_all_monitors_menubar_workarea_verified(state.height_dip, &[]);
    if are_shell_taskbars_hidden() {
        rehide_visible_taskbars();
    }

    let monitor_sigs = topology_monitor_signatures(&topology);
    *state.applied.borrow_mut() = AppBarAppliedState {
        last_applied_monitors: monitor_sigs,
        last_applied_at: Some(Instant::now()),
    };

    if !state.registered.load(Ordering::Acquire) || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }

    // Schedule a one-shot post-cooldown verification timer so if explorer.exe asynchronously
    // re-adjusts rcWork on ANY monitor right after startup/display-change, we immediately re-lock.
    unsafe {
        let _ = SetTimer(
            Some(hwnd),
            VERIFY_WORKAREA_TIMER_ID,
            VERIFY_WORKAREA_DELAY_MS,
            None,
        );
    }

    let applied = AppBarRect {
        left: mon_rc.left,
        top: mon_rc.top,
        right: mon_rc.right,
        bottom: mon_rc.top + desired_height_px,
        dpi,
        height_dip: state.height_dip,
    };

    {
        let mut guard = state.shared_rect.write().unwrap_or_else(|e| e.into_inner());
        *guard = applied;
    }
    {
        let mut all_rects = Vec::with_capacity(topology.len().max(1));
        all_rects.push((primary_hmon, applied));
        for mon in topology.monitors().iter().filter(|m| !m.is_primary) {
            let (l, t, r, _) = mon.metrics.monitor_rect_px();
            let sec_dpi = if mon.metrics.dpi == 0 { 96 } else { mon.metrics.dpi };
            all_rects.push((
                mon.hmonitor,
                compute_top_appbar_rect(l, t, r, state.height_dip, sec_dpi),
            ));
        }
        *state
            .shared_all_rects
            .write()
            .unwrap_or_else(|e| e.into_inner()) = all_rects;
    }
    {
        *state
            .shared_all_hwnds
            .write()
            .unwrap_or_else(|e| e.into_inner()) = vec![hwnd.0 as isize];
    }

    drop(_apply_guard);
    if notify && let Some(cb) = state.on_change.clone() {
        invoke_appbar_callback(&cb, applied);
    }
}

unsafe fn handle_workarea_guard_event(
    hwnd: HWND,
    state: &AppBarWindowState,
    ignore_bottom_cooldown: bool,
) {
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    if is_workarea_update_in_progress()
        || !state.registered.load(Ordering::Acquire)
        || state.in_apply.load(Ordering::Acquire)
    {
        return;
    }
    let topology = MonitorTopology::enumerate_live();
    let current_sigs = topology_monitor_signatures(&topology);
    let (prev_sigs, elapsed) = {
        let applied = state.applied.borrow();
        (
            applied.last_applied_monitors.clone(),
            applied.last_applied_at.map(|t| t.elapsed()),
        )
    };
    let topology_changed = prev_sigs != current_sigs;
    let fullscreen_monitors = crate::window_tracker::fullscreen_monitor_ids();

    let mut any_top_reset = false;
    let mut any_other_drift = false;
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
        let visible_tray = if !are_shell_taskbars_hidden() && mon.is_primary {
            query_visible_bottom_taskbar_top(&mon_rc)
        } else {
            None
        };
        let target = compute_monitor_menubar_work_rect(mon, state.height_dip, visible_tray);
        let Some(cur_work) = query_monitor_workarea(mon.hmonitor) else {
            continue;
        };
        let drift = evaluate_monitor_workarea_drift(
            target.monitor_rect,
            cur_work,
            target.desired_work_rect,
            target.menubar_px,
            false,
            false,
        );
        if drift.is_top_reset() {
            any_top_reset = true;
        } else if drift.needs_reapply() {
            any_other_drift = true;
        }
    }

    let burst_exceeded = {
        let burst = *state.top_reset_burst.borrow();
        match burst.0 {
            Some(window_start) if window_start.elapsed() < TOP_RESET_BURST_WINDOW => {
                burst.1 >= MAX_IMMEDIATE_TOP_RESET_REWRITES_PER_WINDOW
            }
            _ => false,
        }
    };

    let effective_elapsed = if ignore_bottom_cooldown {
        Some(ABN_POSCHANGED_COOLDOWN)
    } else {
        elapsed
    };
    match decide_workarea_guard_action(
        topology_changed,
        any_top_reset,
        any_other_drift,
        is_workarea_update_in_progress(),
        effective_elapsed,
        burst_exceeded,
    ) {
        WorkAreaGuardAction::NoOp => {
            if any_top_reset || any_other_drift {
                unsafe {
                    let _ = SetTimer(
                        Some(hwnd),
                        VERIFY_WORKAREA_TIMER_ID,
                        VERIFY_WORKAREA_DELAY_MS,
                        None,
                    );
                }
            }
        }
        WorkAreaGuardAction::RewriteWorkAreaOnly => {
            if any_top_reset {
                let mut burst = state.top_reset_burst.borrow_mut();
                match burst.0 {
                    Some(start) if start.elapsed() < TOP_RESET_BURST_WINDOW => {
                        burst.1 = burst.1.saturating_add(1);
                    }
                    _ => {
                        *burst = (Some(Instant::now()), 1);
                    }
                }
            }
            let _ = guard_workarea_against_reset(state.height_dip, &fullscreen_monitors);
            if are_shell_taskbars_hidden() {
                rehide_visible_taskbars();
            }
            state.applied.borrow_mut().last_applied_at = Some(Instant::now());
        }
        WorkAreaGuardAction::FullRepositionAll => unsafe {
            apply_top_appbar_position(hwnd, state, true);
        },
    }
}

unsafe extern "system" fn appbar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APPBAR_CALLBACK => {
            if wparam.0 as u32 == ABN_POSCHANGED
                && let Some(state) = unsafe { borrow_appbar_state(hwnd) }
            {
                unsafe {
                    handle_workarea_guard_event(hwnd, &state, false);
                }
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE if wparam.0 as u32 == SPI_SETWORKAREA.0 => {
            if let Some(state) = unsafe { borrow_appbar_state(hwnd) } {
                unsafe {
                    handle_workarea_guard_event(hwnd, &state, false);
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == VERIFY_WORKAREA_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), VERIFY_WORKAREA_TIMER_ID);
            }
            if let Some(state) = unsafe { borrow_appbar_state(hwnd) } {
                unsafe {
                    handle_workarea_guard_event(hwnd, &state, true);
                }
                if are_shell_taskbars_hidden() {
                    rehide_visible_taskbars();
                }
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            if !is_workarea_update_in_progress()
                && let Some(state) = unsafe { borrow_appbar_state(hwnd) }
                && state.registered.load(Ordering::Acquire)
            {
                unsafe {
                    let (mon_rc, _) = query_primary_monitor_and_dpi(hwnd);
                    let baseline_bottom =
                        query_visible_bottom_taskbar_top(&mon_rc).unwrap_or(mon_rc.bottom);
                    refresh_original_workarea_for_display_change(RECT {
                        left: mon_rc.left,
                        top: mon_rc.top,
                        right: mon_rc.right,
                        bottom: baseline_bottom,
                    });
                    apply_top_appbar_position(hwnd, &state, true);
                }
            }
            LRESULT(0)
        }
        WM_APPBAR_REPOSITION | WM_DPICHANGED => {
            if let Some(state) = unsafe { borrow_appbar_state(hwnd) } {
                if msg == WM_APPBAR_REPOSITION {
                    state.reposition_pending.store(false, Ordering::Release);
                }
                if state.registered.load(Ordering::Acquire) {
                    let topology = MonitorTopology::enumerate_live();
                    let current_sigs = topology_monitor_signatures(&topology);
                    let prev_sigs = state.applied.borrow().last_applied_monitors.clone();
                    let mut any_workarea_mismatch = prev_sigs != current_sigs;
                    if !any_workarea_mismatch {
                        for mon in topology.monitors() {
                            let (l, t, r, b) = mon.metrics.monitor_rect_px();
                            let mon_rc = RECT {
                                left: l,
                                top: t,
                                right: r,
                                bottom: b,
                            };
                            let visible_tray = if !are_shell_taskbars_hidden() && mon.is_primary {
                                query_visible_bottom_taskbar_top(&mon_rc)
                            } else {
                                None
                            };
                            let target =
                                compute_monitor_menubar_work_rect(mon, state.height_dip, visible_tray);
                            if query_monitor_workarea(mon.hmonitor) != Some(target.desired_work_rect) {
                                any_workarea_mismatch = true;
                                break;
                            }
                        }
                    }
                    if any_workarea_mismatch {
                        unsafe {
                            apply_top_appbar_position(hwnd, &state, true);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe {
                let _ = KillTimer(Some(hwnd), VERIFY_WORKAREA_TIMER_ID);
            }
            // Detach `GWLP_USERDATA` and clear `registered` BEFORE `SHAppBarMessage(ABM_REMOVE)`
            // so synchronous `WM_SETTINGCHANGE(SPI_SETWORKAREA)` / `ABN_POSCHANGED` callbacks
            // pumped during `ABM_REMOVE` never alias `AppBarWindowState` or re-clamp `rcWork`.
            if let Some(state) = unsafe { take_appbar_state(hwnd) } {
                state
                    .shared_all_rects
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
                state
                    .shared_all_hwnds
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
                if state.registered.swap(false, Ordering::AcqRel) {
                    send_abm_remove_with(hwnd, |abd| unsafe {
                        let _ = SHAppBarMessage(ABM_REMOVE, abd);
                    });
                }
            }
            let _ = ACTIVE_APPBAR_HWND.compare_exchange(
                hwnd.0 as isize,
                0,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            unregister_appbar_hwnd(hwnd.0 as isize);
            if !are_shell_taskbars_hidden() {
                let _ = restore_all_original_workareas(true);
            }
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), VERIFY_WORKAREA_TIMER_ID);
            }
            unregister_appbar_hwnd(hwnd.0 as isize);
            if let Some(state) = unsafe { take_appbar_state(hwnd) } {
                state
                    .shared_all_rects
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
                state
                    .shared_all_hwnds
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
                if state.registered.swap(false, Ordering::AcqRel) {
                    send_abm_remove_with(hwnd, |abd| unsafe {
                        let _ = SHAppBarMessage(ABM_REMOVE, abd);
                    });
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ---------------------------------------------------------------------------
// One-Shot Multi-Monitor Per-MenuBar AppBar + Interior-Seam Static WorkArea Setup
// ---------------------------------------------------------------------------

/// Callback message routed to each per-monitor `MenuBar` `HWND`'s AppBar subclass.
pub const WM_MENUBAR_APPBAR_CALLBACK: u32 = WM_USER + 0x181;
const MENUBAR_APPBAR_SUBCLASS_ID: usize = 0x524D_4142;
const INTERIOR_SEAM_FALLBACK_DELAY_MS: u64 = 120;

static ABN_REENTRANT_LOCK: AtomicBool = AtomicBool::new(false);

struct AbnReentrancyGuard;

impl AbnReentrancyGuard {
    #[inline]
    fn try_enter() -> Option<Self> {
        (!ABN_REENTRANT_LOCK.swap(true, Ordering::AcqRel)).then_some(Self)
    }
}

impl Drop for AbnReentrancyGuard {
    fn drop(&mut self) {
        ABN_REENTRANT_LOCK.store(false, Ordering::Release);
    }
}

/// Pure `ABN_POSCHANGED` idempotency & anti-loop decision per `(hmonitor, topology_epoch)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbnPosChangedDecision {
    /// `mi.rcWork.top == mon.top + menubar_px`: immediate equality short-circuit (0 syscalls).
    ShortCircuitAlreadyAligned,
    /// Monitor currently hosts a `TrueFullscreen` window (Iron Law 2: zero `rcWork` mutation
    /// and zero retry-budget consumption during fullscreen).
    SuppressedTrueFullscreen,
    /// Re-entrant `ABN_POSCHANGED` or active workarea update in flight: 0 operations.
    BlockedReentrancy,
    /// Already retried once in this `topology_epoch` on `hmonitor`: capped at `<= 1` retry.
    CappedMaxOncePerEpoch,
    /// WorkArea top drifted (`mi.rcWork.top != mon.top + menubar_px`) and 0 retries used so far
    /// in `topology_epoch`: execute single retry.
    RetryOnce,
}

/// Tracks per-`(hmonitor, topology_epoch)` `ABN_POSCHANGED` retry budget (strictly `<= 1` per epoch).
#[derive(Debug, Default, Clone)]
pub struct AbnPosChangedGuard {
    retried_in_epoch: HashSet<(isize, u64)>,
}

impl AbnPosChangedGuard {
    pub fn reset_for_epoch(&mut self, topology_epoch: u64) {
        self.retried_in_epoch
            .retain(|&(_, epoch)| epoch == topology_epoch);
    }

    pub fn decide(
        &mut self,
        hmonitor: isize,
        topology_epoch: u64,
        current_work_top: i32,
        mon_top: i32,
        menubar_px: i32,
        reentrant_or_updating: bool,
    ) -> AbnPosChangedDecision {
        self.decide_with_fullscreen(
            hmonitor,
            topology_epoch,
            current_work_top,
            mon_top,
            menubar_px,
            reentrant_or_updating,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn decide_with_fullscreen(
        &mut self,
        hmonitor: isize,
        topology_epoch: u64,
        current_work_top: i32,
        mon_top: i32,
        menubar_px: i32,
        reentrant_or_updating: bool,
        is_fullscreen: bool,
    ) -> AbnPosChangedDecision {
        let expected_top = mon_top.saturating_add(menubar_px.max(1));
        if current_work_top == expected_top {
            return AbnPosChangedDecision::ShortCircuitAlreadyAligned;
        }
        if is_fullscreen {
            return AbnPosChangedDecision::SuppressedTrueFullscreen;
        }
        if reentrant_or_updating {
            return AbnPosChangedDecision::BlockedReentrancy;
        }
        if !self.retried_in_epoch.insert((hmonitor, topology_epoch)) {
            return AbnPosChangedDecision::CappedMaxOncePerEpoch;
        }
        AbnPosChangedDecision::RetryOnce
    }
}

/// Mathematical zero-loop guard recording `(hwnd, topology_epoch)` so pre-existing maximized
/// windows are realigned via `SetWindowPlacement` **at most 1 time** per display topology epoch,
/// with a monotonic `min_valid_epoch` watermark so pruned historical epochs can NEVER be re-claimed.
#[derive(Debug, Default, Clone)]
pub struct ZoomedPlacementOnceGuard {
    touched: HashSet<(isize, u64)>,
    min_valid_epoch: u64,
}

impl ZoomedPlacementOnceGuard {
    /// Returns `true` strictly on the first claim for `(hwnd, topology_epoch)` when
    /// `topology_epoch >= self.min_valid_epoch`; every subsequent attempt in the same epoch or any
    /// pruned historical epoch (`< min_valid_epoch`) returns `false` forever.
    #[inline]
    pub fn try_claim(&mut self, hwnd: isize, topology_epoch: u64) -> bool {
        hwnd != 0
            && topology_epoch >= self.min_valid_epoch
            && self.touched.insert((hwnd, topology_epoch))
    }

    #[inline]
    pub fn was_claimed(&self, hwnd: isize, topology_epoch: u64) -> bool {
        self.touched.contains(&(hwnd, topology_epoch))
    }

    #[inline]
    pub fn min_valid_epoch(&self) -> u64 {
        self.min_valid_epoch
    }

    pub fn prune_older_epochs(&mut self, min_epoch: u64) {
        self.min_valid_epoch = self.min_valid_epoch.max(min_epoch);
        let floor = self.min_valid_epoch;
        self.touched.retain(|&(_, epoch)| epoch >= floor);
    }
}

/// Pure candidate metadata for one-shot pre-existing maximized window alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreExistingZoomedCandidate {
    pub hwnd: isize,
    pub topology_epoch: u64,
    pub was_zoomed_before_setup: bool,
    pub is_zoomed: bool,
    pub is_true_fullscreen: bool,
    pub ext_top: i32,
    pub mon_top: i32,
    pub menubar_px: i32,
}

/// Pure one-shot startup alignment action computed strictly inside Step 4 of
/// [`setup_monitor_workareas_once`] for windows that were already open before the shell launched.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PreExistingStartupAlignAction {
    /// Window is already below the MenuBar, is `TrueFullscreen`, or belongs to another monitor.
    Skip,
    /// Pre-existing `IsZoomed` non-`TrueFullscreen` window overlapping `[mon.top, required_top)`:
    /// align cleanly into `work_rect` while preserving DWM invisible frame border overhang.
    RealignMaximized {
        target_raw_rect: RECT,
        required_ext_top: i32,
    },
    /// Pre-existing non-`IsZoomed` (floating / left-right half-snapped) window whose visible top
    /// edge intrudes above the MenuBar (`ext.top < required_top - 1` and `ext.top >= mon.top - 16`):
    /// shift down by `dy = required_top - ext.top`, clamping height to `work_rect.bottom` only for
    /// resizable (`WS_THICKFRAME`) windows.
    ShiftFloatingBelowMenuBar {
        target_raw_rect: RECT,
        resize_height: bool,
    },
}

/// Pure eligibility filter for pre-existing non-`IsZoomed` (floating / half-snapped) windows
/// overlapping the top MenuBar band before `setup_monitor_workareas_once` runs.
///
/// Rejects toolbars/popups/overlays (`WS_EX_TOOLWINDOW`, `WS_EX_NOACTIVATE`, `WS_EX_TRANSPARENT`,
/// captionless `WS_POPUP`), tiny utility widgets (`< 120×60` px), windows whose visible top sits
/// on an upper monitor (`ext.top < mon.top - 16`), and windows already clear of the MenuBar.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn is_preexisting_floating_overlap_candidate(
    is_zoomed: bool,
    is_true_fullscreen: bool,
    style: u32,
    ex_style: u32,
    ext_rect: RECT,
    mon_rect: RECT,
    menubar_px: i32,
) -> bool {
    if is_zoomed || is_true_fullscreen {
        return false;
    }
    if (ex_style & (WS_EX_TRANSPARENT.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0)) != 0 {
        return false;
    }
    // Skip captionless floating popups / splash / HUD surfaces.
    if (style & WS_POPUP.0) != 0 && (style & WS_CAPTION.0) == 0 {
        return false;
    }
    let ext_w = ext_rect.right.saturating_sub(ext_rect.left);
    let ext_h = ext_rect.bottom.saturating_sub(ext_rect.top);
    if ext_w < 120 || ext_h < 60 {
        return false;
    }
    // Skip windows whose top edge belongs to an upper stacked display (only tail hangs down).
    if ext_rect.top < mon_rect.top.saturating_sub(16) {
        return false;
    }
    let required_top = mon_rect.top.saturating_add(menubar_px.max(1));
    ext_rect.top < required_top.saturating_sub(1)
}

/// Computes the exact one-shot startup alignment action and DWM-frame-compensated `RECT` for a
/// pre-existing window (either `IsZoomed` maximized or non-`IsZoomed` floating/half-snapped)
/// strictly inside Step 4 of [`setup_monitor_workareas_once`].
#[allow(clippy::too_many_arguments)]
pub fn compute_preexisting_startup_align_action(
    is_zoomed: bool,
    is_true_fullscreen: bool,
    style: u32,
    ex_style: u32,
    raw_rect: RECT,
    ext_rect: RECT,
    mon_rect: RECT,
    work_rect: RECT,
    menubar_px: i32,
) -> PreExistingStartupAlignAction {
    if is_true_fullscreen {
        return PreExistingStartupAlignAction::Skip;
    }
    let eff_menubar = menubar_px.max(1);
    let required_top = work_rect
        .top
        .max(mon_rect.top.saturating_add(eff_menubar))
        .min(mon_rect.bottom.saturating_sub(1));
    let work_bottom = work_rect
        .bottom
        .max(required_top.saturating_add(1))
        .min(mon_rect.bottom);

    // DWM invisible resize border insets around the visible extended frame (`clamped 0..=32 px`).
    let pad_left = ext_rect.left.saturating_sub(raw_rect.left).clamp(0, 32);
    let pad_top = ext_rect.top.saturating_sub(raw_rect.top).clamp(0, 32);
    let pad_right = raw_rect.right.saturating_sub(ext_rect.right).clamp(0, 32);
    let pad_bottom = raw_rect.bottom.saturating_sub(ext_rect.bottom).clamp(0, 32);

    if is_zoomed {
        if ext_rect.top >= required_top.saturating_sub(2) {
            return PreExistingStartupAlignAction::Skip;
        }
        let target_raw_rect = RECT {
            left: work_rect.left.saturating_sub(pad_left),
            top: required_top.saturating_sub(pad_top),
            right: work_rect.right.saturating_add(pad_right),
            bottom: work_bottom.saturating_add(pad_bottom),
        };
        return PreExistingStartupAlignAction::RealignMaximized {
            target_raw_rect,
            required_ext_top: required_top,
        };
    }

    if !is_preexisting_floating_overlap_candidate(
        false,
        false,
        style,
        ex_style,
        ext_rect,
        mon_rect,
        eff_menubar,
    ) {
        return PreExistingStartupAlignAction::Skip;
    }
    if ext_rect.top >= required_top.saturating_sub(1) {
        return PreExistingStartupAlignAction::Skip;
    }

    let dy = required_top.saturating_sub(ext_rect.top);
    let raw_h = raw_rect.bottom.saturating_sub(raw_rect.top).max(1);
    let new_raw_top = raw_rect.top.saturating_add(dy);
    let shifted_raw_bottom = new_raw_top.saturating_add(raw_h);
    let max_raw_bottom = work_bottom.saturating_add(pad_bottom);
    let is_resizable = (style & WS_THICKFRAME.0) != 0;

    let (new_raw_bottom, resize_height) = if is_resizable && shifted_raw_bottom > max_raw_bottom {
        let min_bottom = new_raw_top.saturating_add(64);
        let clamped = max_raw_bottom.max(min_bottom);
        (clamped, clamped != shifted_raw_bottom)
    } else {
        (shifted_raw_bottom, false)
    };

    PreExistingStartupAlignAction::ShiftFloatingBelowMenuBar {
        target_raw_rect: RECT {
            left: raw_rect.left,
            top: new_raw_top,
            right: raw_rect.right,
            bottom: new_raw_bottom,
        },
        resize_height,
    }
}

/// Pure eligibility + one-shot `(hwnd, topology_epoch)` claim check for Step 4 of
/// [`setup_monitor_workareas_once`].
///
/// Returns `true` strictly once per `(hwnd, topology_epoch)` when `candidate` qualifies for
/// `GetWindowPlacement` + `SetWindowPlacement`, allowing callers to drop all mutexes **before**
/// invoking cross-process Win32 APIs.
#[inline]
pub fn try_claim_preexisting_zoomed_realign(
    guard: &mut ZoomedPlacementOnceGuard,
    candidate: PreExistingZoomedCandidate,
) -> bool {
    if candidate.hwnd == 0
        || !candidate.was_zoomed_before_setup
        || !candidate.is_zoomed
        || candidate.is_true_fullscreen
    {
        return false;
    }
    let clearance_threshold = candidate
        .mon_top
        .saturating_add(candidate.menubar_px.max(1))
        .saturating_sub(2);
    if candidate.ext_top >= clearance_threshold {
        return false;
    }
    guard.try_claim(candidate.hwnd, candidate.topology_epoch)
}

/// Evaluates `candidate` against [`ZoomedPlacementOnceGuard`] and invokes `align_fn(hwnd)` at most
/// once per `(hwnd, topology_epoch)` strictly when `was_zoomed_before_setup && is_zoomed &&
/// !is_true_fullscreen && ext_top < mon_top + menubar_px - 2`.
pub fn realign_preexisting_zoomed_window_once_with<F>(
    guard: &mut ZoomedPlacementOnceGuard,
    candidate: PreExistingZoomedCandidate,
    align_fn: F,
) -> bool
where
    F: FnOnce(isize),
{
    if !try_claim_preexisting_zoomed_realign(guard, candidate) {
        return false;
    }
    align_fn(candidate.hwnd);
    true
}

/// Claims `candidate` inside `menubar_appbar_registry`, immediately releases the registry mutex,
/// and only then invokes `align_fn(hwnd)` outside the lock so cross-process Win32 calls can never
/// stall `handle_menubar_abn_poschanged` or UI-thread fullscreen state updates.
#[cfg(test)]
fn claim_and_realign_zoomed_unlocked_with<F>(cand: PreExistingZoomedCandidate, align_fn: F) -> bool
where
    F: FnOnce(isize) -> bool,
{
    let should_align = {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        try_claim_preexisting_zoomed_realign(&mut reg.zoomed_once, cand)
    };
    if should_align {
        align_fn(cand.hwnd)
    } else {
        false
    }
}

/// Epoch-fenced claim-and-execute helper used by Step 4 of [`setup_monitor_workareas_once`] for
/// BOTH pre-existing `IsZoomed` and pre-existing top-overlapping floating/snapped windows:
/// atomically verifies `reg.active_setup_epoch == topology_epoch`, claims `(hwnd, topology_epoch)`
/// in `reg.zoomed_once` (`<= 1` per `(hwnd, topology_epoch)`), immediately drops the registry
/// mutex, and only then executes `align_fn(hwnd)` outside all locks.
fn claim_and_align_preexisting_for_active_epoch_with<F>(
    raw_hwnd: isize,
    topology_epoch: u64,
    hide_native_taskbars: bool,
    stop_flag: Option<&AtomicBool>,
    align_fn: F,
) -> bool
where
    F: FnOnce(isize) -> bool,
{
    if raw_hwnd == 0
        || topology_epoch == 0
        || stop_flag.is_some_and(|f| f.load(Ordering::Acquire))
        || (hide_native_taskbars && !are_shell_taskbars_hidden())
    {
        return false;
    }
    let should_align = {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if reg.active_setup_epoch != topology_epoch {
            false
        } else {
            reg.zoomed_once.try_claim(raw_hwnd, topology_epoch)
        }
    };
    if should_align {
        align_fn(raw_hwnd)
    } else {
        false
    }
}

/// Epoch-fenced variant of `claim_and_realign_zoomed_unlocked_with` used by tests and legacy
/// callers: atomically verifies `reg.active_setup_epoch == cand.topology_epoch` and
/// `!reg.fullscreen_monitors.contains(&hmon_id)` under the registry lock, claims
/// `(hwnd, topology_epoch)` in `zoomed_once`, drops the lock, and only then runs `align_fn`.
#[cfg(test)]
fn claim_and_realign_zoomed_for_active_epoch_with<F>(
    cand: PreExistingZoomedCandidate,
    hmon_id: isize,
    hide_native_taskbars: bool,
    stop_flag: Option<&AtomicBool>,
    align_fn: F,
) -> bool
where
    F: FnOnce(isize) -> bool,
{
    if stop_flag.is_some_and(|f| f.load(Ordering::Acquire))
        || (hide_native_taskbars && !are_shell_taskbars_hidden())
        || cand.topology_epoch == 0
    {
        return false;
    }
    let should_align = {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if reg.active_setup_epoch != cand.topology_epoch
            || (hmon_id != 0 && reg.fullscreen_monitors.contains(&hmon_id))
        {
            false
        } else {
            try_claim_preexisting_zoomed_realign(&mut reg.zoomed_once, cand)
        }
    };
    if should_align {
        align_fn(cand.hwnd)
    } else {
        false
    }
}

/// Executes `ABM_QUERYPOS` followed by **mandatory restoration of the full `bar_rect`** before
/// `ABM_SETPOS` so Explorer cannot zero out negative-X left-monitor coordinates (e.g. `-1920`) or
/// interior stacked-monitor top coordinates (e.g. `top = 1440`).
pub fn apply_abm_query_and_setpos_with<Q, S>(
    hwnd: HWND,
    callback_msg: u32,
    bar_rect: RECT,
    mut abm_query: Q,
    mut abm_setpos: S,
) -> APPBARDATA
where
    Q: FnMut(&mut APPBARDATA),
    S: FnMut(&mut APPBARDATA),
{
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: callback_msg,
        uEdge: ABE_TOP,
        rc: bar_rect,
        lParam: LPARAM(0),
    };
    abm_query(&mut abd);
    // Iron Law 3.3: forcibly reassign full `bar_rect` after `ABM_QUERYPOS` so negative-X or
    // stacked interior-seam coordinates can never be clamped/zeroed before `ABM_SETPOS`!
    abd.uEdge = ABE_TOP;
    abd.rc = bar_rect;
    abm_setpos(&mut abd);
    abd
}

#[derive(Debug, Clone, Copy)]
struct PerMonitorAppBarEntry {
    hmonitor: isize,
    mon_rect: RECT,
    bar_rect: RECT,
    menubar_px: i32,
    hide_native_taskbars: bool,
    abm_registered: bool,
}

#[derive(Default)]
struct MenuBarAppBarRegistry {
    topology_epoch: u64,
    active_setup_epoch: u64,
    entries_by_hwnd: HashMap<isize, PerMonitorAppBarEntry>,
    fullscreen_monitors: HashSet<isize>,
    abn_guard: AbnPosChangedGuard,
    zoomed_once: ZoomedPlacementOnceGuard,
}

static MENUBAR_APPBAR_REGISTRY: OnceLock<Mutex<MenuBarAppBarRegistry>> = OnceLock::new();

fn menubar_appbar_registry() -> &'static Mutex<MenuBarAppBarRegistry> {
    MENUBAR_APPBAR_REGISTRY.get_or_init(|| Mutex::new(MenuBarAppBarRegistry::default()))
}

#[inline]
fn is_workarea_setup_aborted(
    topology_epoch: u64,
    hide_native_taskbars: bool,
    stop_flag: Option<&AtomicBool>,
) -> bool {
    if stop_flag.is_some_and(|f| f.load(Ordering::Acquire))
        || (hide_native_taskbars && !are_shell_taskbars_hidden())
    {
        return true;
    }
    menubar_appbar_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .active_setup_epoch
        != topology_epoch
}

/// Mirrors the live set of `HMONITOR` handles currently in `TrueFullscreen` so `ABN_POSCHANGED`
/// and one-shot WorkArea fallbacks strictly obey Iron Law 2 (never touching `rcWork` on a
/// fullscreen display).
pub fn set_appbar_fullscreen_monitors(monitors: &[isize]) {
    let mut reg = menubar_appbar_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    reg.fullscreen_monitors.clear();
    for &hmon in monitors {
        if hmon != 0 {
            reg.fullscreen_monitors.insert(hmon);
        }
    }
}

/// Returns `true` when `hmonitor` is currently marked as hosting a `TrueFullscreen` window.
pub fn is_appbar_monitor_fullscreen(hmonitor: isize) -> bool {
    if hmonitor == 0 {
        return false;
    }
    menubar_appbar_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .fullscreen_monitors
        .contains(&hmonitor)
}

/// Clears in-memory per-MenuBar AppBar state during `emergency_restore_all` (`ABM_REMOVE` is
/// executed by `ExplorerGuard` across `registered_appbars`), invalidating `active_setup_epoch` so
/// any in-flight background `setup_monitor_workareas_once` aborts immediately with 0 mutations.
pub(crate) fn emergency_clear_menubar_appbars() {
    let mut reg = menubar_appbar_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    reg.active_setup_epoch = 0;
    reg.entries_by_hwnd.clear();
    reg.fullscreen_monitors.clear();
    reg.abn_guard.retried_in_epoch.clear();
}

/// Unregisters a single `MenuBar` `HWND`'s AppBar reservation (`SHAppBarMessage(ABM_REMOVE)`)
/// when its monitor is unplugged or window is torn down.
pub fn unregister_menubar_appbar_hwnd(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let was_registered = {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reg.entries_by_hwnd
            .remove(&hwnd)
            .is_some_and(|e| e.abm_registered)
    };
    unregister_appbar_hwnd(hwnd);
    if was_registered {
        let hwnd_win = HWND(hwnd as *mut c_void);
        if unsafe { IsWindow(Some(hwnd_win)) }.as_bool() {
            send_abm_remove_with(hwnd_win, |abd| unsafe {
                let _ = SHAppBarMessage(ABM_REMOVE, abd);
            });
        }
    }
}

/// Installs the lightweight stacked `SetWindowSubclass` on a primary or secondary `MenuBar` `HWND`
/// so it handles `WM_MENUBAR_APPBAR_CALLBACK` (`ABN_POSCHANGED`) with equality short-circuit and
/// cleans up on `WM_NCDESTROY`. Must be called on the `HWND`'s owning UI thread.
pub fn install_menubar_appbar_subclass(hwnd: isize, hmonitor: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let hwnd_win = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd_win)) }.as_bool() {
        return false;
    }
    unsafe {
        SetWindowSubclass(
            hwnd_win,
            Some(menubar_appbar_subclass_proc),
            MENUBAR_APPBAR_SUBCLASS_ID,
            hmonitor as usize,
        )
        .as_bool()
    }
}

unsafe extern "system" fn menubar_appbar_subclass_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    _dw_ref_data: usize,
) -> LRESULT {
    match umsg {
        WM_MENUBAR_APPBAR_CALLBACK => {
            if wparam.0 as u32 == ABN_POSCHANGED {
                handle_menubar_abn_poschanged(hwnd);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            unregister_menubar_appbar_hwnd(hwnd.0 as isize);
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(menubar_appbar_subclass_proc), uid_subclass);
                DefSubclassProc(hwnd, umsg, wparam, lparam)
            }
        }
        _ => unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) },
    }
}

fn handle_menubar_abn_poschanged(hwnd: HWND) {
    let raw_hwnd = hwnd.0 as isize;
    if raw_hwnd == 0 {
        return;
    }
    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let entry_and_epoch = {
        let reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reg.entries_by_hwnd
            .get(&raw_hwnd)
            .copied()
            .map(|e| (e, reg.topology_epoch))
    };
    let Some((entry, epoch)) = entry_and_epoch else {
        return;
    };
    if !entry.abm_registered || entry.hmonitor == 0 {
        return;
    }

    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(HMONITOR(entry.hmonitor as *mut c_void), &mut mi).as_bool() } {
        return;
    }

    // Fast-path equality short-circuit BEFORE touching re-entrancy locks or retry counters:
    // if `mi.rcWork.top == mon.top + menubar_px`, immediately return with 0 operations!
    if mi.rcWork.top == entry.mon_rect.top.saturating_add(entry.menubar_px) {
        return;
    }

    let reentrant_guard = AbnReentrancyGuard::try_enter();
    let blocked = reentrant_guard.is_none() || is_workarea_update_in_progress();
    let decision = {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let is_fs = reg.fullscreen_monitors.contains(&entry.hmonitor);
        reg.abn_guard.decide_with_fullscreen(
            entry.hmonitor,
            epoch,
            mi.rcWork.top,
            entry.mon_rect.top,
            entry.menubar_px,
            blocked,
            is_fs,
        )
    };
    if decision != AbnPosChangedDecision::RetryOnce {
        return;
    }

    let _ = apply_abm_query_and_setpos_with(
        hwnd,
        WM_MENUBAR_APPBAR_CALLBACK,
        entry.bar_rect,
        |abd| unsafe {
            let _ = SHAppBarMessage(ABM_QUERYPOS, abd);
        },
        |abd| unsafe {
            let _ = SHAppBarMessage(ABM_SETPOS, abd);
        },
    );
    mark_workarea_modified();

    // If this monitor has an interior shared top seam (e.g. bottom secondary `y = 1440`) where
    // Explorer ignores `ABE_TOP` `ABM_SETPOS`, apply silent kernel `SPI_SETWORKAREA(flags = 0)` once.
    let mut mi_after = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let required_top = entry.mon_rect.top.saturating_add(entry.menubar_px);
    if unsafe { GetMonitorInfoW(HMONITOR(entry.hmonitor as *mut c_void), &mut mi_after).as_bool() }
        && mi_after.rcWork.top < required_top
    {
        let mut work_rect = RECT {
            left: entry.mon_rect.left,
            top: required_top.min(entry.mon_rect.bottom.saturating_sub(1)),
            right: entry.mon_rect.right,
            bottom: if entry.hide_native_taskbars {
                entry.mon_rect.bottom
            } else {
                mi_after.rcWork.bottom.max(required_top + 1)
            },
        };
        if unsafe {
            SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some(&mut work_rect as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .is_ok()
        {
            mark_workarea_modified();
        }
    }
}

fn hide_all_native_taskbars_exhaustively() -> usize {
    let mut hidden_count = 0usize;
    let mut trays = find_all_tray_hwnds();

    // Explicit `FindWindowExW(HWND::default(), prev, w!("Shell_SecondaryTrayWnd"), ...)` loop
    // guaranteeing every secondary taskbar across 2, 3, or more monitors is discovered & registered.
    unsafe {
        let mut prev_sec: Option<HWND> = None;
        for _ in 0..64 {
            let Ok(sec) = FindWindowExW(
                Some(HWND::default()),
                prev_sec,
                w!("Shell_SecondaryTrayWnd"),
                PCWSTR::null(),
            ) else {
                break;
            };
            if sec.0.is_null() {
                break;
            }
            let raw = sec.0 as isize;
            if crate::explorer_guard::is_discoverable_explorer_tray_hwnd(sec)
                && !trays.contains(&raw)
            {
                trays.push(raw);
            }
            prev_sec = Some(sec);
        }
    }

    for raw in trays {
        if raw == 0 {
            continue;
        }
        register_hidden_hwnd(raw);
        let hwnd = HWND(raw as *mut c_void);
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() {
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
                if IsWindowVisible(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                hidden_count += 1;
            }
        }
    }
    hidden_count
}

#[derive(Debug, Clone, Copy)]
struct PreExistingStartupWindow {
    hwnd: isize,
    initial_hmon: isize,
    was_zoomed_before_setup: bool,
}

#[derive(Debug, Default)]
struct PreExistingStartupSnapshot {
    candidates: Vec<PreExistingStartupWindow>,
    monitors_with_candidates: HashSet<isize>,
    pre_setup_true_fullscreen_monitors: HashSet<isize>,
}

fn read_window_extended_bounds_px(hwnd: HWND) -> Option<(RECT, RECT)> {
    let mut raw_rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut raw_rc) }.is_err() {
        return None;
    }
    let mut ext_rc = raw_rc;
    let _ = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext_rc as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    };
    Some((raw_rc, ext_rc))
}

fn is_excluded_overlay_process(pid: u32) -> bool {
    let (exe_path, _) = crate::window_tracker::query_process_exe_and_aumid(pid);
    exe_path
        .as_deref()
        .and_then(|p| p.to_str())
        .is_some_and(|exe| {
            crate::window_tracker::is_screenshot_or_overlay_exe(exe)
                || crate::window_tracker::is_wallpaper_engine_or_lively_exe(exe)
        })
}

fn snapshot_preexisting_startup_windows(
    menubar_px_by_hmon: &HashMap<isize, i32>,
) -> PreExistingStartupSnapshot {
    struct ScanCtx<'a> {
        current_pid: u32,
        fg_raw: isize,
        d3d_fs_active: bool,
        menubar_px_by_hmon: &'a HashMap<isize, i32>,
        out: PreExistingStartupSnapshot,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut ScanCtx<'_>) };
        let raw = hwnd.0 as isize;
        if raw == 0
            || !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || unsafe { IsIconic(hwnd) }.as_bool()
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
        let mut cls_buf = [0u16; 96];
        let cls_len = unsafe { GetClassNameW(hwnd, &mut cls_buf) } as usize;
        let cls = crate::utf16_slice_to_string(&cls_buf[..cls_len]);
        if crate::window_tracker::is_shell_desktop_or_taskbar_class(&cls) {
            return BOOL(1);
        }
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & WS_EX_TRANSPARENT.0) != 0
            || (ex_style & (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0))
                == (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0)
        {
            return BOOL(1);
        }
        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if hmon.is_invalid() {
            return BOOL(1);
        }
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(hmon, &mut mi).as_bool() } {
            return BOOL(1);
        }
        let Some((raw_rc, ext_rc)) = read_window_extended_bounds_px(hwnd) else {
            return BOOL(1);
        };
        let is_zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let hmon_id = hmon.0 as isize;
        let mb_px = ctx.menubar_px_by_hmon.get(&hmon_id).copied().unwrap_or(28);
        let d3d_hit = ctx.d3d_fs_active && raw == ctx.fg_raw;

        // Cheap geometry pre-filter before querying process exe names so non-overlapping windows
        // incur zero `OpenProcess` / `QueryFullProcessImageNameW` calls.
        let required_top = mi.rcMonitor.top.saturating_add(mb_px.max(1));
        let potentially_overlapping = is_zoomed
            || d3d_hit
            || (ext_rc.top < required_top.saturating_sub(1)
                && ext_rc.top >= mi.rcMonitor.top.saturating_sub(16));
        if !potentially_overlapping {
            return BOOL(1);
        }
        if is_excluded_overlay_process(pid) {
            return BOOL(1);
        }

        let is_fs = crate::window_tracker::is_true_fullscreen_window_on_monitor(
            d3d_hit,
            (ext_rc.left, ext_rc.top, ext_rc.right, ext_rc.bottom),
            Some((raw_rc.left, raw_rc.top, raw_rc.right, raw_rc.bottom)),
            (
                mi.rcMonitor.left,
                mi.rcMonitor.top,
                mi.rcMonitor.right,
                mi.rcMonitor.bottom,
            ),
            mi.rcWork.top,
            mb_px,
            is_zoomed,
            style,
        );
        if is_fs {
            ctx.out.pre_setup_true_fullscreen_monitors.insert(hmon_id);
            return BOOL(1);
        }

        if is_zoomed
            || is_preexisting_floating_overlap_candidate(
                false,
                false,
                style,
                ex_style,
                ext_rc,
                mi.rcMonitor,
                mb_px,
            )
        {
            ctx.out.candidates.push(PreExistingStartupWindow {
                hwnd: raw,
                initial_hmon: hmon_id,
                was_zoomed_before_setup: is_zoomed,
            });
            ctx.out.monitors_with_candidates.insert(hmon_id);
        }
        BOOL(1)
    }

    let d3d_fs_active = unsafe { SHQueryUserNotificationState() }
        .map(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
        .unwrap_or(false);
    let mut ctx = ScanCtx {
        current_pid: unsafe { GetCurrentProcessId() },
        fg_raw: unsafe { GetForegroundWindow() }.0 as isize,
        d3d_fs_active,
        menubar_px_by_hmon,
        out: PreExistingStartupSnapshot::default(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut ScanCtx<'_> as isize));
    }
    ctx.out
}

/// One-shot Win32 executor for a pre-existing `IsZoomed` non-`TrueFullscreen` window inside Step 4
/// of [`setup_monitor_workareas_once`]:
/// 1. Targeted single-HWND `WM_SETTINGCHANGE(SPI_SETWORKAREA)` (NEVER `HWND_BROADCAST`);
/// 2. Flicker-free `GetWindowPlacement` + `SetWindowPlacement`;
/// 3. If `DWMWA_EXTENDED_FRAME_BOUNDS.top < required_ext_top - 2` still persists (e.g. silent
///    `SPI_SETWORKAREA(flags = 0)` on stacked secondary or Electron/WinUI3 no-op), applies
///    DWM-frame-compensated `SetWindowPos(..., SWP_FRAMECHANGED)`;
/// 4. Final fallback strictly if STILL overlapping and `IsZoomed`: single restore+remaximize
///    `SetWindowPlacement` (`SW_SHOWNOACTIVATE` -> `SW_SHOWMAXIMIZED`, preserving normal rect).
///
/// Always invoked strictly ONCE per `(hwnd, topology_epoch)` outside ALL mutexes.
fn realign_preexisting_maximized_hwnd_once(
    h: HWND,
    target_raw_rect: RECT,
    required_ext_top: i32,
) -> bool {
    let mut out: usize = 0;
    // Targeted single-HWND workarea refresh (never `HWND_BROADCAST`).
    unsafe {
        let _ = SendMessageTimeoutW(
            h,
            WM_SETTINGCHANGE,
            WPARAM(SPI_SETWORKAREA.0 as usize),
            LPARAM(0),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            30,
            Some(&mut out),
        );
    }

    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let have_wp = unsafe { GetWindowPlacement(h, &mut wp) }.is_ok();
    let mut any_ok = false;
    if have_wp && unsafe { SetWindowPlacement(h, &wp) }.is_ok() {
        any_ok = true;
    }

    let still_overlapping = |hwnd: HWND| -> bool {
        read_window_extended_bounds_px(hwnd)
            .is_some_and(|(_, ext)| ext.top < required_ext_top.saturating_sub(2))
    };
    if !still_overlapping(h) {
        return any_ok;
    }

    let w = target_raw_rect
        .right
        .saturating_sub(target_raw_rect.left)
        .max(1);
    let height = target_raw_rect
        .bottom
        .saturating_sub(target_raw_rect.top)
        .max(1);
    if unsafe {
        SetWindowPos(
            h,
            None,
            target_raw_rect.left,
            target_raw_rect.top,
            w,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        )
    }
    .is_ok()
    {
        any_ok = true;
    }

    if !still_overlapping(h) {
        return any_ok;
    }

    if have_wp && unsafe { IsZoomed(h) }.as_bool() {
        let mut wp_restore = wp;
        wp_restore.showCmd = SW_SHOWNOACTIVATE.0 as u32;
        let _ = unsafe { SetWindowPlacement(h, &wp_restore) };
        let mut wp_max = wp;
        wp_max.showCmd = SW_SHOWMAXIMIZED.0 as u32;
        if unsafe { SetWindowPlacement(h, &wp_max) }.is_ok() {
            any_ok = true;
        }
    }

    any_ok
}

/// One-shot Win32 executor for a pre-existing non-`IsZoomed` (floating / half-snapped) window
/// whose top edge overlaps the MenuBar at startup. Always invoked strictly ONCE per
/// `(hwnd, topology_epoch)` outside ALL mutexes.
fn shift_preexisting_floating_hwnd_once(
    h: HWND,
    target_raw_rect: RECT,
    resize_height: bool,
) -> bool {
    let w = target_raw_rect
        .right
        .saturating_sub(target_raw_rect.left)
        .max(1);
    let height = target_raw_rect
        .bottom
        .saturating_sub(target_raw_rect.top)
        .max(1);
    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    if !resize_height {
        flags |= SWP_NOSIZE;
    }
    unsafe {
        SetWindowPos(
            h,
            None,
            target_raw_rect.left,
            target_raw_rect.top,
            w,
            height,
            flags,
        )
    }
    .is_ok()
}

/// Evaluates whether a pre-existing `IsZoomed` window is `TrueFullscreen` during Step 4 of
/// [`setup_monitor_workareas_once`] (immediately after silent `SPI_SETWORKAREA(flags = 0)` /
/// `ABM_SETPOS` updated kernel `mi.rcWork.top` before already-maximized windows were notified).
///
/// Uses `pre_setup_work_top` (`mi.rcWork.top` captured BEFORE `setup_monitor_workareas_once`
/// mutated `rcWork`) so a regular `Win+↑` maximized window (`IsZoomed && (raw.top <= mon.top - 4 ||
/// WS_THICKFRAME) && WS_CAPTION`) on an unreserved monitor (e.g. stacked bottom secondary
/// `y = 1440` or auto-hidden native taskbar) is accurately aligned rather than misclassified as
/// `TrueFullscreen`, while genuine `F11` / borderless / D3D fullscreen windows remain 100% untouched.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
    d3d_fullscreen_on_monitor: bool,
    ext_rect: (i32, i32, i32, i32),
    raw_window_rect: Option<(i32, i32, i32, i32)>,
    monitor_rect: (i32, i32, i32, i32),
    pre_setup_work_top: i32,
    menubar_px: i32,
    is_zoomed: bool,
    style: u32,
) -> bool {
    crate::window_tracker::is_true_fullscreen_window_on_monitor(
        d3d_fullscreen_on_monitor,
        ext_rect,
        raw_window_rect,
        monitor_rect,
        pre_setup_work_top,
        menubar_px,
        is_zoomed,
        style,
    )
}

/// Summary report returned by [`setup_monitor_workareas_once`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SetupMonitorWorkAreasReport {
    pub topology_epoch: u64,
    pub aborted: bool,
    pub hidden_tray_count: usize,
    pub registered_appbars: usize,
    pub fallback_spi_monitors: usize,
    pub realigned_zoomed_windows: usize,
    pub realigned_floating_windows: usize,
}

/// Executes strict one-shot static multi-monitor WorkArea setup for `topology_epoch`:
/// 1. Exhaustively hides `Shell_TrayWnd` and all `Shell_SecondaryTrayWnd` instances (registered in
///    `emergency_restore_all`);
/// 2. Verifies each monitor's independent top-level `MenuBar` `HWND` sits at exact
///    `(mon.rc_monitor.left, mon.rc_monitor.top)` (preserving negative-X left origins like `-1920`
///    and positive stacked origins like `1440` with zero `.max(0)` clamping);
/// 3. Locks `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`, registers per-monitor `ABM_NEW` +
///    `ABM_QUERYPOS` + forced `abd.rc = bar_rect` + `ABM_SETPOS` on each `MenuBar` `HWND`, then
///    after a single `120 ms` one-shot delay silently applies `SPI_SETWORKAREA(flags = 0)` on any
///    monitor whose `mi.rcWork.top < mon.top + menubar_px` (e.g. interior shared top seam);
/// 4. Realigns pre-existing non-`TrueFullscreen` windows (both `IsZoomed` maximized windows and
///    floating/half-snapped windows whose visible top intrudes above `mon.top + menubar_px`),
///    guarded by `HashSet<(isize, u64)>` (`<= 1` per `(hwnd, topology_epoch)`) strictly outside
///    `menubar_appbar_registry`.
pub fn setup_monitor_workareas_once(
    topology_epoch: u64,
    menubar_hwnds_by_monitor: &[(isize, isize)],
    menubar_height_dip: u32,
    hide_native_taskbars: bool,
    stop_flag: Option<&AtomicBool>,
) -> SetupMonitorWorkAreasReport {
    let mut report = SetupMonitorWorkAreasReport {
        topology_epoch,
        ..Default::default()
    };
    if topology_epoch == 0
        || stop_flag.is_some_and(|f| f.load(Ordering::Acquire))
        || (hide_native_taskbars && !are_shell_taskbars_hidden())
    {
        report.aborted = true;
        return report;
    }

    let _dpi_guard = crate::dpi::ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let _ = capture_original_workarea_once();
    let topology = MonitorTopology::enumerate_live();

    let mut menubar_px_by_hmon = HashMap::with_capacity(topology.len());
    let mut pre_setup_work_top_by_hmon = HashMap::with_capacity(topology.len());
    for mon in topology.monitors() {
        let px = compute_menubar_height_px_for_scale(menubar_height_dip as f32, mon.metrics.scale);
        menubar_px_by_hmon.insert(mon.hmonitor, px);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work_top = if mon.hmonitor != 0
            && unsafe { GetMonitorInfoW(HMONITOR(mon.hmonitor as *mut c_void), &mut mi).as_bool() }
        {
            mi.rcWork.top
        } else {
            mon.metrics.work_rect_px.1
        };
        pre_setup_work_top_by_hmon.insert(mon.hmonitor, work_top);
    }

    // Snapshot pre-existing maximized + top-overlapping floating windows AND pre-existing genuine
    // TrueFullscreen monitors BEFORE mutating `rcWork`, preventing Frame-0 mid-setup fullscreen
    // misclassification races during the 120 ms settle delay.
    let startup_snap = snapshot_preexisting_startup_windows(&menubar_px_by_hmon);

    // 1. Wait for `TaskbarKeepHiddenGuard`'s initial `ABM_SETSTATE(ABS_AUTOHIDE)` if in flight,
    //    then hide primary `Shell_TrayWnd` and ALL `Shell_SecondaryTrayWnd` instances so Explorer
    //    cannot asynchronously wipe stacked secondary `rcWork` after our 120 ms fallback.
    if hide_native_taskbars {
        crate::explorer_guard::wait_for_native_taskbar_autohide_settled(
            Duration::from_millis(600),
            stop_flag,
        );
        if stop_flag.is_some_and(|f| f.load(Ordering::Acquire)) || !are_shell_taskbars_hidden() {
            report.aborted = true;
            return report;
        }
        report.hidden_tray_count = hide_all_native_taskbars_exhaustively();
    }

    // Prune stale AppBar HWNDs that are no longer part of the active topology, and atomically
    // claim `active_setup_epoch = topology_epoch` (rejecting out-of-order older epochs).
    let active_mb_hwnds: HashSet<isize> = menubar_hwnds_by_monitor
        .iter()
        .filter_map(|&(_, hwnd)| (hwnd != 0).then_some(hwnd))
        .collect();
    let stale_hwnds_opt: Option<Vec<isize>> = {
        let mut reg = menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if topology_epoch < reg.topology_epoch {
            None
        } else {
            reg.topology_epoch = topology_epoch;
            reg.active_setup_epoch = topology_epoch;
            reg.abn_guard.reset_for_epoch(topology_epoch);
            reg.zoomed_once
                .prune_older_epochs(topology_epoch.saturating_sub(2));
            Some(
                reg.entries_by_hwnd
                    .keys()
                    .copied()
                    .filter(|h| !active_mb_hwnds.contains(h))
                    .collect(),
            )
        }
    };
    let Some(stale_hwnds) = stale_hwnds_opt else {
        report.aborted = true;
        return report;
    };
    for stale in stale_hwnds {
        unregister_menubar_appbar_hwnd(stale);
    }

    // Hold `AbnReentrancyGuard` across the entire `ABM_SETPOS` + `120 ms` settle + one-shot
    // `SPI_SETWORKAREA` window so self-echoed `ABN_POSCHANGED` messages arriving on the UI thread
    // before the 120 ms interior-seam fallback never consume the `<= 1` per-epoch retry budget.
    let _setup_abn_guard = AbnReentrancyGuard::try_enter();

    // 2 & 3a. Verify MenuBar coordinates (zero `.max(0)` clamping) and register per-monitor AppBars.
    for mon in topology.monitors() {
        if is_workarea_setup_aborted(topology_epoch, hide_native_taskbars, stop_flag) {
            report.aborted = true;
            return report;
        }
        let (l, t, r, b) = mon.metrics.monitor_rect_px();
        let mon_rect = RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let menubar_px = menubar_px_by_hmon
            .get(&mon.hmonitor)
            .copied()
            .unwrap_or_else(|| {
                compute_menubar_height_px_for_scale(menubar_height_dip as f32, mon.metrics.scale)
            });
        let bar_rect = RECT {
            left: mon_rect.left,
            top: mon_rect.top,
            right: mon_rect.right,
            bottom: mon_rect.top.saturating_add(menubar_px),
        };

        let mb_hwnd_raw = menubar_hwnds_by_monitor
            .iter()
            .find_map(|&(hmon, hwnd)| (hmon == mon.hmonitor && hwnd != 0).then_some(hwnd))
            .or_else(|| {
                mon.is_primary.then(|| {
                    menubar_hwnds_by_monitor
                        .iter()
                        .find_map(|&(hmon, hwnd)| (hmon == 0 && hwnd != 0).then_some(hwnd))
                })?
            });

        let Some(raw_hwnd) = mb_hwnd_raw else {
            continue;
        };
        let hwnd = HWND(raw_hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            continue;
        }

        // Verify independent MenuBar HWND sits at exact `(mon.left, mon.top)` (never `.max(0)`!).
        if unsafe { IsWindowVisible(hwnd) }.as_bool() {
            let mut mb_rc = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut mb_rc) }.is_ok()
                && ((mb_rc.left - mon_rect.left).abs() > 1 || (mb_rc.top - mon_rect.top).abs() > 1)
            {
                crate::logger::log_warn(format!(
                    "menubar HWND 0x{raw_hwnd:x} origin=({},{}) drifted from monitor 0x{:x} origin=({},{}); snapping without .max(0)",
                    mb_rc.left, mb_rc.top, mon.hmonitor, mon_rect.left, mon_rect.top
                ));
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        mon_rect.left,
                        mon_rect.top,
                        0,
                        0,
                        SWP_NOSIZE
                            | SWP_NOZORDER
                            | SWP_NOACTIVATE
                            | SWP_NOSENDCHANGING
                            | SWP_ASYNCWINDOWPOS,
                    );
                }
            }
        }

        let already_registered = {
            let reg = menubar_appbar_registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            reg.entries_by_hwnd
                .get(&raw_hwnd)
                .is_some_and(|e| e.abm_registered)
        };

        let mut abm_ok = already_registered;
        if !already_registered {
            register_appbar_hwnd(raw_hwnd);
            let mut new_abd = APPBARDATA {
                cbSize: size_of::<APPBARDATA>() as u32,
                hWnd: hwnd,
                uCallbackMessage: WM_MENUBAR_APPBAR_CALLBACK,
                uEdge: ABE_TOP,
                rc: bar_rect,
                lParam: LPARAM(0),
            };
            abm_ok = unsafe { SHAppBarMessage(ABM_NEW, &mut new_abd) } != 0;
            if !abm_ok {
                unregister_appbar_hwnd(raw_hwnd);
            }
        }

        {
            let mut reg = menubar_appbar_registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if reg.active_setup_epoch != topology_epoch {
                drop(reg);
                if abm_ok && !already_registered {
                    unregister_menubar_appbar_hwnd(raw_hwnd);
                }
                report.aborted = true;
                return report;
            }
            reg.entries_by_hwnd.insert(
                raw_hwnd,
                PerMonitorAppBarEntry {
                    hmonitor: mon.hmonitor,
                    mon_rect,
                    bar_rect,
                    menubar_px,
                    hide_native_taskbars,
                    abm_registered: abm_ok,
                },
            );
        }

        if abm_ok {
            let _ = apply_abm_query_and_setpos_with(
                hwnd,
                WM_MENUBAR_APPBAR_CALLBACK,
                bar_rect,
                |abd| unsafe {
                    let _ = SHAppBarMessage(ABM_QUERYPOS, abd);
                },
                |abd| unsafe {
                    let _ = SHAppBarMessage(ABM_SETPOS, abd);
                },
            );
            mark_workarea_modified();
            report.registered_appbars += 1;
        }
    }

    // 3b. Wait 120 ms once (waking early on shutdown / emergency restore / superseding epoch) so
    //     Explorer finishes processing exposed-edge `ABM_SETPOS` messages before we run the single
    //     interior-seam kernel fallback.
    let mut waited_ms = 0u64;
    while waited_ms < INTERIOR_SEAM_FALLBACK_DELAY_MS {
        if is_workarea_setup_aborted(topology_epoch, hide_native_taskbars, stop_flag) {
            report.aborted = true;
            return report;
        }
        let step = (INTERIOR_SEAM_FALLBACK_DELAY_MS - waited_ms).min(15);
        thread::sleep(Duration::from_millis(step));
        waited_ms += step;
    }
    if is_workarea_setup_aborted(topology_epoch, hide_native_taskbars, stop_flag) {
        report.aborted = true;
        return report;
    }

    // One-Shot kernel `SPI_SETWORKAREA(flags = 0)` fallback for monitors whose `mi.rcWork.top <
    // mon.top + menubar_px` (such as vertically stacked lower monitors with interior top seam y=1440)
    // or where hidden native secondary taskbars left residual bottom deduction.
    let live_d3d_fs_active = unsafe { SHQueryUserNotificationState() }
        .map(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
        .unwrap_or(false);
    let live_fg_hmon = if live_d3d_fs_active {
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_invalid() {
            unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) }.0 as isize
        } else {
            0
        }
    } else {
        0
    };
    for mon in topology.monitors() {
        if is_workarea_setup_aborted(topology_epoch, hide_native_taskbars, stop_flag) {
            report.aborted = true;
            return report;
        }
        let skip_for_fs = startup_snap
            .pre_setup_true_fullscreen_monitors
            .contains(&mon.hmonitor)
            || (live_d3d_fs_active && mon.hmonitor == live_fg_hmon)
            || (!startup_snap.monitors_with_candidates.contains(&mon.hmonitor)
                && is_appbar_monitor_fullscreen(mon.hmonitor));
        if skip_for_fs {
            continue;
        }
        let (l, t, r, b) = mon.metrics.monitor_rect_px();
        let menubar_px = menubar_px_by_hmon
            .get(&mon.hmonitor)
            .copied()
            .unwrap_or_else(|| {
                compute_menubar_height_px_for_scale(menubar_height_dip as f32, mon.metrics.scale)
            });
        let required_top = t.saturating_add(menubar_px).min(b.saturating_sub(1));
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(HMONITOR(mon.hmonitor as *mut c_void), &mut mi).as_bool() } {
            continue;
        }
        let bottom_residual_claim = hide_native_taskbars && mi.rcWork.bottom < b.saturating_sub(2);
        if mi.rcWork.top < required_top || bottom_residual_claim {
            let mut work_rect = RECT {
                left: l,
                top: required_top,
                right: r,
                bottom: if hide_native_taskbars {
                    b
                } else {
                    mi.rcWork.bottom.max(required_top + 1)
                },
            };
            if unsafe {
                SystemParametersInfoW(
                    SPI_SETWORKAREA,
                    0,
                    Some(&mut work_rect as *mut RECT as *mut c_void),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                )
            }
            .is_ok()
            {
                mark_workarea_modified();
                report.fallback_spi_monitors += 1;
            }
        }
    }
    drop(_setup_abn_guard);

    // 4. One-Shot startup alignment strictly for pre-existing non-`TrueFullscreen` windows (BOTH
    //    `IsZoomed` maximized windows and floating/half-snapped windows whose visible top edge
    //    intrudes above `mon.top + menubar_px`), capped at `<= 1` per `(hwnd, topology_epoch)` via
    //    `HashSet<(isize, u64)>` and executed strictly outside `menubar_appbar_registry` mutex.
    if !startup_snap.candidates.is_empty() {
        let d3d_fs_active = unsafe { SHQueryUserNotificationState() }
            .map(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
            .unwrap_or(false);
        let fg_raw = unsafe { GetForegroundWindow() }.0 as isize;
        let current_pid = unsafe { GetCurrentProcessId() };

        for item in startup_snap.candidates {
            if is_workarea_setup_aborted(topology_epoch, hide_native_taskbars, stop_flag) {
                report.aborted = true;
                return report;
            }
            let raw_hwnd = item.hwnd;
            let hwnd = HWND(raw_hwnd as *mut c_void);
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
                continue;
            }
            let mut pid: u32 = 0;
            unsafe {
                let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            if pid == 0 || pid == current_pid {
                continue;
            }
            let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            if hmon.is_invalid() {
                continue;
            }
            let hmon_id = hmon.0 as isize;
            if startup_snap
                .pre_setup_true_fullscreen_monitors
                .contains(&hmon_id)
                || (d3d_fs_active && raw_hwnd == fg_raw)
                || (hmon_id != item.initial_hmon && is_appbar_monitor_fullscreen(hmon_id))
            {
                continue;
            }
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !unsafe { GetMonitorInfoW(hmon, &mut mi).as_bool() } {
                continue;
            }
            let Some(&menubar_px) = menubar_px_by_hmon.get(&hmon_id) else {
                continue;
            };
            let Some((raw_rc, ext_rc)) = read_window_extended_bounds_px(hwnd) else {
                continue;
            };
            let is_zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
            let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
            let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            let pre_setup_work_top = pre_setup_work_top_by_hmon
                .get(&hmon_id)
                .copied()
                .unwrap_or(mi.rcWork.top);
            let is_true_fs = is_preexisting_zoomed_true_fullscreen_after_workarea_setup(
                d3d_fs_active && raw_hwnd == fg_raw,
                (ext_rc.left, ext_rc.top, ext_rc.right, ext_rc.bottom),
                Some((raw_rc.left, raw_rc.top, raw_rc.right, raw_rc.bottom)),
                (
                    mi.rcMonitor.left,
                    mi.rcMonitor.top,
                    mi.rcMonitor.right,
                    mi.rcMonitor.bottom,
                ),
                pre_setup_work_top,
                menubar_px,
                is_zoomed && item.was_zoomed_before_setup,
                style,
            );
            let action = compute_preexisting_startup_align_action(
                is_zoomed,
                is_true_fs,
                style,
                ex_style,
                raw_rc,
                ext_rc,
                mi.rcMonitor,
                mi.rcWork,
                menubar_px,
            );
            match action {
                PreExistingStartupAlignAction::Skip => {}
                PreExistingStartupAlignAction::RealignMaximized {
                    target_raw_rect,
                    required_ext_top,
                } => {
                    if claim_and_align_preexisting_for_active_epoch_with(
                        raw_hwnd,
                        topology_epoch,
                        hide_native_taskbars,
                        stop_flag,
                        |target| {
                            realign_preexisting_maximized_hwnd_once(
                                HWND(target as *mut c_void),
                                target_raw_rect,
                                required_ext_top,
                            )
                        },
                    ) {
                        report.realigned_zoomed_windows += 1;
                    }
                }
                PreExistingStartupAlignAction::ShiftFloatingBelowMenuBar {
                    target_raw_rect,
                    resize_height,
                } => {
                    if claim_and_align_preexisting_for_active_epoch_with(
                        raw_hwnd,
                        topology_epoch,
                        hide_native_taskbars,
                        stop_flag,
                        |target| {
                            shift_preexisting_floating_hwnd_once(
                                HWND(target as *mut c_void),
                                target_raw_rect,
                                resize_height,
                            )
                        },
                    ) {
                        report.realigned_floating_windows += 1;
                    }
                }
            }
        }
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_top_appbar_rect_scales_with_dpi() {
        let r_100 = compute_top_appbar_rect(0, 0, 1920, 28, 96);
        assert_eq!(r_100.width(), 1920);
        assert_eq!(r_100.height(), 28);
        assert!((r_100.scale_factor() - 1.0).abs() < 1e-5);

        let r_150 = compute_top_appbar_rect(0, 0, 2560, 28, 144);
        assert_eq!(r_150.height(), 42);
        assert!((r_150.scale_factor() - 1.5).abs() < 1e-5);

        let r_200 = compute_top_appbar_rect(100, 50, 3940, 28, 192);
        assert_eq!(r_200.left, 100);
        assert_eq!(r_200.top, 50);
        assert_eq!(r_200.bottom, 50 + 56);
        assert_eq!(r_200.height(), 56);
    }

    #[test]
    fn compute_top_appbar_rect_handles_zero_dpi_safely() {
        let r = compute_top_appbar_rect(0, 0, 1920, 28, 0);
        assert_eq!(r.dpi, 96);
        assert_eq!(r.height(), 28);
    }

    #[test]
    fn compute_primary_workarea_rect_reaches_monitor_bottom_never_pushed_up() {
        let mon_1080 = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let work_100 = compute_primary_workarea_rect(mon_1080, DEFAULT_MENUBAR_HEIGHT_DIP, 96);
        assert_eq!(work_100.left, mon_1080.left);
        assert_eq!(work_100.top, mon_1080.top + 28);
        assert_eq!(work_100.right, mon_1080.right);
        assert_eq!(work_100.bottom, mon_1080.bottom);

        let mon_1440 = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        let work_150 = compute_primary_workarea_rect(mon_1440, DEFAULT_MENUBAR_HEIGHT_DIP, 144);
        assert_eq!(work_150.top, 42);
        assert_eq!(work_150.bottom, mon_1440.bottom);

        let mon_offset_4k = RECT {
            left: -3840,
            top: 100,
            right: 0,
            bottom: 2260,
        };
        let work_200 = compute_primary_workarea_rect(mon_offset_4k, DEFAULT_MENUBAR_HEIGHT_DIP, 192);
        assert_eq!(work_200.left, -3840);
        assert_eq!(work_200.top, 156);
        assert_eq!(work_200.right, 0);
        assert_eq!(work_200.bottom, mon_offset_4k.bottom);
    }

    #[test]
    fn abn_poschanged_guard_prevents_workarea_oscillation_loop() {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let desired = compute_primary_workarea_rect(mon, DEFAULT_MENUBAR_HEIGHT_DIP, 96);
        let drifted = RECT {
            bottom: 1032,
            ..desired
        };

        // Same monitor + matching workarea -> NoOp (breaks self-triggered echo).
        assert_eq!(
            decide_abn_poschanged_action(
                Some((mon, 96)),
                (mon, 96),
                Some(desired),
                desired,
                Some(Duration::from_secs(5)),
            ),
            AbnAction::NoOp
        );

        // Same monitor + drifted workarea inside cooldown -> NoOp (breaks tight ping-pong).
        assert_eq!(
            decide_abn_poschanged_action(
                Some((mon, 96)),
                (mon, 96),
                Some(drifted),
                desired,
                Some(Duration::from_millis(50)),
            ),
            AbnAction::NoOp
        );

        // Same monitor + drifted workarea after cooldown -> EnforceWorkAreaOnly (never re-runs ABM_SETPOS).
        assert_eq!(
            decide_abn_poschanged_action(
                Some((mon, 96)),
                (mon, 96),
                Some(drifted),
                desired,
                Some(Duration::from_millis(600)),
            ),
            AbnAction::EnforceWorkAreaOnly
        );

        // Monitor resolution or DPI changed -> FullReposition.
        assert_eq!(
            decide_abn_poschanged_action(
                Some((mon, 96)),
                (mon, 144),
                Some(desired),
                desired,
                Some(Duration::from_millis(10)),
            ),
            AbnAction::FullReposition
        );
    }

    #[test]
    fn appbar_wnd_proc_close_destroys_window_and_drops_state_without_leak() {
        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _explorer_serial = crate::explorer_guard::tests::lock_test_state();

        let hinst = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };
        let class_name = w!("RuneMacShellAppBarStateDropTest");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(appbar_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassExW(&wc);
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name,
                w!("AppBarStateDropTest"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW(AppBarStateDropTest)")
        };

        let canary = Arc::new(());
        let canary_cb = Arc::clone(&canary);
        let state = Rc::new(AppBarWindowState {
            height_dip: 28,
            shared_rect: Arc::new(RwLock::new(AppBarRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 28,
                dpi: 96,
                height_dip: 28,
            })),
            shared_all_rects: Arc::new(RwLock::new(Vec::new())),
            shared_all_hwnds: Arc::new(RwLock::new(Vec::new())),
            on_change: Some(Arc::new(move |_| {
                let _ = &canary_cb;
            })),
            reposition_pending: Arc::new(AtomicBool::new(false)),
            registered: AtomicBool::new(false),
            in_apply: AtomicBool::new(false),
            applied: RefCell::new(AppBarAppliedState::default()),
            top_reset_burst: RefCell::new((None, 0)),
        });
        unsafe {
            store_appbar_state(hwnd, state);
        }
        assert_eq!(Arc::strong_count(&canary), 2);

        // Dispatch `WM_CLOSE` synchronously via `appbar_wnd_proc` (`registered == false`, so zero
        // live `SHAppBarMessage` calls) and verify `WM_NCDESTROY` frees `Box<AppBarWindowState>`.
        unsafe {
            let _ = appbar_wnd_proc(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            let mut msg = MSG::default();
            while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                &mut msg,
                None,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
            )
            .as_bool()
            {}
        }
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
        assert_eq!(
            Arc::strong_count(&canary),
            1,
            "AppBarWindowState and its callback Arc must be freed when hwnd closes"
        );
    }

    #[test]
    fn abm_new_failure_clears_userdata_before_destroy_and_drops_state_once() {
        use std::sync::atomic::{AtomicIsize, AtomicUsize};

        struct DropCanary {
            drops: Arc<AtomicUsize>,
            _payload: Box<[u8; 64]>,
        }
        impl Drop for DropCanary {
            fn drop(&mut self) {
                self.drops.fetch_add(1, Ordering::AcqRel);
            }
        }

        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _explorer_serial = crate::explorer_guard::tests::lock_test_state();

        // Case 1: Normal `SHAppBarMessage(ABM_NEW) == 0` failure path while `hwnd` is alive.
        let drops = Arc::new(AtomicUsize::new(0));
        let canary = DropCanary {
            drops: Arc::clone(&drops),
            _payload: Box::new([0xA5; 64]),
        };
        let on_change: Option<GeometryCallback> = Some(Arc::new(move |_| {
            let _ = &canary;
        }));
        let shared_rect = Arc::new(RwLock::new(AppBarRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
            dpi: 96,
            height_dip: 28,
        }));
        let reposition_pending = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel::<Result<isize>>(1);
        let observed_hwnd = Arc::new(AtomicIsize::new(0));
        let observed_clone = Arc::clone(&observed_hwnd);

        let handle = thread::spawn(move || {
            run_appbar_thread_with_abm_new(
                28,
                shared_rect,
                on_change,
                reposition_pending,
                tx,
                move |abd| {
                    let raw = abd.hWnd.0 as isize;
                    observed_clone.store(raw, Ordering::Release);
                    assert!(
                        crate::explorer_guard::tests::is_appbar_hwnd_registered(raw),
                        "hwnd must be registered in ExplorerGuard before ABM_NEW"
                    );
                    false
                },
            );
        });

        let res = rx.recv().expect("appbar error result channel");
        handle
            .join()
            .expect("appbar thread must not double-free or panic on ABM_NEW == 0");

        let raw = observed_hwnd.load(Ordering::Acquire);
        assert_ne!(raw, 0);
        match res {
            Err(ShellWin32Error::InvalidState(msg)) => {
                assert!(msg.contains("ABM_NEW"), "unexpected error message: {msg}");
            }
            other => panic!("expected InvalidState(ABM_NEW), got {other:?}"),
        }
        assert!(
            !unsafe { IsWindow(Some(HWND(raw as *mut c_void))) }.as_bool(),
            "failed ABM_NEW must destroy the host HWND"
        );
        assert!(
            !crate::explorer_guard::tests::is_appbar_hwnd_registered(raw),
            "failed ABM_NEW must unregister HWND from ExplorerGuard"
        );
        assert_eq!(
            drops.load(Ordering::Acquire),
            1,
            "AppBarWindowState must be dropped exactly once on ABM_NEW == 0"
        );

        // Case 2: Re-entrant `DestroyWindow(hwnd)` inside `ABM_NEW` returning `false` (so
        // `WM_NCDESTROY` already reclaimed `AppBarWindowState` before error cleanup ran).
        let drops_reentrant = Arc::new(AtomicUsize::new(0));
        let canary_reentrant = DropCanary {
            drops: Arc::clone(&drops_reentrant),
            _payload: Box::new([0x5A; 64]),
        };
        let on_change_reentrant: Option<GeometryCallback> = Some(Arc::new(move |_| {
            let _ = &canary_reentrant;
        }));
        let shared_rect_reentrant = Arc::new(RwLock::new(AppBarRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
            dpi: 96,
            height_dip: 28,
        }));
        let pending_reentrant = Arc::new(AtomicBool::new(false));
        let (tx2, rx2) = mpsc::sync_channel::<Result<isize>>(1);
        let observed_reentrant = Arc::new(AtomicIsize::new(0));
        let observed_reentrant_clone = Arc::clone(&observed_reentrant);

        let handle2 = thread::spawn(move || {
            run_appbar_thread_with_abm_new(
                28,
                shared_rect_reentrant,
                on_change_reentrant,
                pending_reentrant,
                tx2,
                move |abd| {
                    observed_reentrant_clone.store(abd.hWnd.0 as isize, Ordering::Release);
                    unsafe {
                        let _ = DestroyWindow(abd.hWnd);
                    }
                    false
                },
            );
        });

        let res2 = rx2.recv().expect("reentrant appbar error result channel");
        handle2
            .join()
            .expect("reentrant destroy during ABM_NEW(false) must not double-free");
        assert!(res2.is_err());
        let raw2 = observed_reentrant.load(Ordering::Acquire);
        assert!(!crate::explorer_guard::tests::is_appbar_hwnd_registered(raw2));
        assert_eq!(
            drops_reentrant.load(Ordering::Acquire),
            1,
            "AppBarWindowState must be dropped exactly once even if HWND died inside ABM_NEW(false)"
        );

        // Case 3: Re-entrant `DestroyWindow(hwnd)` (and `GWLP_USERDATA` clear while `hwnd` stays
        // alive) inside `ABM_NEW` returning `true` MUST roll back via `ABM_REMOVE` and drop once.
        let drops_dead_ok = Arc::new(AtomicUsize::new(0));
        let remove_calls_dead_ok = Arc::new(AtomicUsize::new(0));
        let canary_dead_ok = DropCanary {
            drops: Arc::clone(&drops_dead_ok),
            _payload: Box::new([0x3C; 64]),
        };
        let on_change_dead_ok: Option<GeometryCallback> = Some(Arc::new(move |_| {
            let _ = &canary_dead_ok;
        }));
        let shared_rect_dead_ok = Arc::new(RwLock::new(AppBarRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
            dpi: 96,
            height_dip: 28,
        }));
        let pending_dead_ok = Arc::new(AtomicBool::new(false));
        let (tx3, rx3) = mpsc::sync_channel::<Result<isize>>(1);
        let observed_dead_ok = Arc::new(AtomicIsize::new(0));
        let observed_dead_ok_clone = Arc::clone(&observed_dead_ok);
        let remove_calls_dead_ok_clone = Arc::clone(&remove_calls_dead_ok);

        let handle3 = thread::spawn(move || {
            run_appbar_thread_with_abm_ops(
                28,
                shared_rect_dead_ok,
                on_change_dead_ok,
                pending_dead_ok,
                tx3,
                move |abd| {
                    observed_dead_ok_clone.store(abd.hWnd.0 as isize, Ordering::Release);
                    unsafe {
                        let _ = DestroyWindow(abd.hWnd);
                    }
                    true
                },
                move |_abd| {
                    remove_calls_dead_ok_clone.fetch_add(1, Ordering::AcqRel);
                },
            );
        });

        let res3 = rx3.recv().expect("dead-hwnd ABM_NEW(true) error channel");
        handle3
            .join()
            .expect("dead-hwnd ABM_NEW(true) must fail cleanly without UAF or double-free");
        assert!(res3.is_err());
        let raw3 = observed_dead_ok.load(Ordering::Acquire);
        assert!(!crate::explorer_guard::tests::is_appbar_hwnd_registered(raw3));
        assert_eq!(
            remove_calls_dead_ok.load(Ordering::Acquire),
            1,
            "ABM_NEW returning true before error exit must roll back registration via ABM_REMOVE"
        );
        assert_eq!(
            drops_dead_ok.load(Ordering::Acquire),
            1,
            "AppBarWindowState must be dropped exactly once when HWND died inside ABM_NEW(true)"
        );

        let drops_cleared_ok = Arc::new(AtomicUsize::new(0));
        let remove_calls_cleared_ok = Arc::new(AtomicUsize::new(0));
        let canary_cleared_ok = DropCanary {
            drops: Arc::clone(&drops_cleared_ok),
            _payload: Box::new([0x99; 64]),
        };
        let on_change_cleared_ok: Option<GeometryCallback> = Some(Arc::new(move |_| {
            let _ = &canary_cleared_ok;
        }));
        let shared_rect_cleared_ok = Arc::new(RwLock::new(AppBarRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
            dpi: 96,
            height_dip: 28,
        }));
        let pending_cleared_ok = Arc::new(AtomicBool::new(false));
        let (tx3b, rx3b) = mpsc::sync_channel::<Result<isize>>(1);
        let observed_cleared_ok = Arc::new(AtomicIsize::new(0));
        let observed_cleared_ok_clone = Arc::clone(&observed_cleared_ok);
        let remove_calls_cleared_ok_clone = Arc::clone(&remove_calls_cleared_ok);

        let handle3b = thread::spawn(move || {
            run_appbar_thread_with_abm_ops(
                28,
                shared_rect_cleared_ok,
                on_change_cleared_ok,
                pending_cleared_ok,
                tx3b,
                move |abd| {
                    observed_cleared_ok_clone.store(abd.hWnd.0 as isize, Ordering::Release);
                    let _ = unsafe { take_appbar_state(abd.hWnd) };
                    true
                },
                move |_abd| {
                    remove_calls_cleared_ok_clone.fetch_add(1, Ordering::AcqRel);
                },
            );
        });
        assert!(rx3b.recv().expect("cleared-userdata ABM_NEW(true) error channel").is_err());
        handle3b.join().expect("cleared-userdata ABM_NEW(true) join");
        let raw3b = observed_cleared_ok.load(Ordering::Acquire);
        assert!(!unsafe { IsWindow(Some(HWND(raw3b as *mut c_void))) }.as_bool());
        assert!(!crate::explorer_guard::tests::is_appbar_hwnd_registered(raw3b));
        assert_eq!(remove_calls_cleared_ok.load(Ordering::Acquire), 1);
        assert_eq!(drops_cleared_ok.load(Ordering::Acquire), 1);

        // Case 4: Null / bogus dead HWND and live HWND with `GWLP_USERDATA == 0` boundaries.
        unsafe {
            destroy_appbar_hwnd_and_reclaim_state(HWND::default());
            destroy_appbar_hwnd_and_reclaim_state(HWND(0x7FFF_CAFE as *mut c_void));
        }
        let hinst = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };
        let empty_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("RuneMacShellAppBarHost"),
                w!("EmptyUserDataAppBarTest"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW(EmptyUserDataAppBarTest)")
        };
        unsafe {
            destroy_appbar_hwnd_and_reclaim_state(empty_hwnd);
            let mut msg = MSG::default();
            while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                &mut msg,
                None,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
            )
            .as_bool()
            {}
        }
        assert!(!unsafe { IsWindow(Some(empty_hwnd)) }.as_bool());

        // Case 5: 40-cycle soak of `ABM_NEW == 0` error cleanup verifying every host HWND is
        // destroyed, unregistered from `ExplorerGuard`, and drops `AppBarWindowState` 1-for-1.
        let soak_drops = Arc::new(AtomicUsize::new(0));
        for cycle in 0..40usize {
            let canary = DropCanary {
                drops: Arc::clone(&soak_drops),
                _payload: Box::new([0x7E; 64]),
            };
            let cb: Option<GeometryCallback> = Some(Arc::new(move |_| {
                let _ = &canary;
            }));
            let rect = Arc::new(RwLock::new(AppBarRect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
                dpi: 96,
                height_dip: 28,
            }));
            let pending = Arc::new(AtomicBool::new(false));
            let (tx_i, rx_i) = mpsc::sync_channel::<Result<isize>>(1);
            let iter_hwnd = Arc::new(AtomicIsize::new(0));
            let iter_hwnd_out = Arc::clone(&iter_hwnd);
            run_appbar_thread_with_abm_new(28, rect, cb, pending, tx_i, move |abd| {
                iter_hwnd_out.store(abd.hWnd.0 as isize, Ordering::Release);
                false
            });
            unsafe {
                let mut msg = MSG::default();
                while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                    &mut msg,
                    None,
                    0,
                    0,
                    windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
                )
                .as_bool()
                {}
            }
            assert!(rx_i.recv().expect("soak error channel").is_err());
            let iter_raw = iter_hwnd.load(Ordering::Acquire);
            assert_ne!(iter_raw, 0);
            assert!(
                !unsafe { IsWindow(Some(HWND(iter_raw as *mut c_void))) }.as_bool(),
                "cycle {cycle}: host HWND must be destroyed on ABM_NEW == 0"
            );
            assert!(
                !crate::explorer_guard::tests::is_appbar_hwnd_registered(iter_raw),
                "cycle {cycle}: host HWND must be unregistered on ABM_NEW == 0"
            );
            assert_eq!(soak_drops.load(Ordering::Acquire), cycle + 1);
        }
    }

    #[test]
    fn appbar_wnd_proc_survives_reentrant_close_and_callback_panic_without_uaf() {
        use std::sync::atomic::AtomicUsize;

        struct DropCanary(Arc<AtomicUsize>);
        impl Drop for DropCanary {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::AcqRel);
            }
        }

        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _explorer_serial = crate::explorer_guard::tests::lock_test_state();

        let class_name = w!("RuneMacShellAppBarHost");
        let hinst = unsafe { GetModuleHandleW(None).expect("GetModuleHandleW") };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(appbar_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassExW(&wc);
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name,
                w!("AppBarReentrantAndPanicTest"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW(AppBarReentrantAndPanicTest)")
        };

        let drops = Arc::new(AtomicUsize::new(0));
        let canary = DropCanary(Arc::clone(&drops));
        let panic_hits = Arc::new(AtomicUsize::new(0));
        let panic_hits_cb = Arc::clone(&panic_hits);
        let on_change: GeometryCallback = Arc::new(move |_| {
            let _ = &canary;
            panic_hits_cb.fetch_add(1, Ordering::AcqRel);
            panic!("synthetic appbar callback panic across FFI");
        });

        // 1. Panicking callback MUST be caught before crossing `extern "system" fn`.
        invoke_appbar_callback(
            &on_change,
            AppBarRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 28,
                dpi: 96,
                height_dip: 28,
            },
        );
        assert_eq!(panic_hits.load(Ordering::Acquire), 1);

        let state = Rc::new(AppBarWindowState {
            height_dip: 28,
            shared_rect: Arc::new(RwLock::new(AppBarRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 28,
                dpi: 96,
                height_dip: 28,
            })),
            shared_all_rects: Arc::new(RwLock::new(Vec::new())),
            shared_all_hwnds: Arc::new(RwLock::new(Vec::new())),
            on_change: Some(on_change),
            reposition_pending: Arc::new(AtomicBool::new(true)),
            // `registered = false` avoids mutating the host's live desktop AppBar table while
            // still exercising stack-borrowed `Rc` survival across synchronous `WM_CLOSE`.
            registered: AtomicBool::new(false),
            in_apply: AtomicBool::new(false),
            applied: RefCell::new(AppBarAppliedState {
                last_applied_monitors: Vec::new(),
                last_applied_at: Some(Instant::now() - Duration::from_secs(10)),
            }),
            top_reset_burst: RefCell::new((None, 0)),
        });
        unsafe {
            store_appbar_state(hwnd, state);
        }

        // 2. Simulate an outer stack frame holding `borrow_appbar_state(hwnd)` while a re-entrant
        //    `WM_CLOSE` detaches `GWLP_USERDATA` and destroys `hwnd`, followed by re-entrant
        //    `WM_SETTINGCHANGE(SPI_SETWORKAREA)` / `WM_APPBAR_CALLBACK(ABN_POSCHANGED)`.
        let outer_borrow = unsafe { borrow_appbar_state(hwnd) }.expect("live appbar state");
        unsafe {
            let _ = appbar_wnd_proc(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            assert!(
                borrow_appbar_state(hwnd).is_none(),
                "WM_CLOSE must clear GWLP_USERDATA immediately"
            );
            let _ = appbar_wnd_proc(
                hwnd,
                WM_SETTINGCHANGE,
                WPARAM(SPI_SETWORKAREA.0 as usize),
                LPARAM(0),
            );
            let _ = appbar_wnd_proc(
                hwnd,
                WM_APPBAR_CALLBACK,
                WPARAM(ABN_POSCHANGED as usize),
                LPARAM(0),
            );
            let mut msg = MSG::default();
            while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                &mut msg,
                None,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
            )
            .as_bool()
            {}
        }
        // State must NOT have been freed while `outer_borrow` is still alive on the stack!
        assert_eq!(drops.load(Ordering::Acquire), 0);
        assert_eq!(outer_borrow.height_dip, 28);
        drop(outer_borrow);
        assert_eq!(
            drops.load(Ordering::Acquire),
            1,
            "AppBarWindowState must drop exactly once after outer stack frame releases its Rc"
        );
    }

    #[test]
    fn claim_and_realign_zoomed_unlocked_never_holds_registry_mutex_across_win32_placement() {
        let _explorer_serial = crate::explorer_guard::tests::lock_test_state();
        let epoch = 0xDEAD_BEEF_0001_u64;
        let stubborn_hwnd = 0x7777_0001_isize;
        let fullscreen_hwnd = 0x7777_0002_isize;

        let cand = PreExistingZoomedCandidate {
            hwnd: stubborn_hwnd,
            topology_epoch: epoch,
            was_zoomed_before_setup: true,
            is_zoomed: true,
            is_true_fullscreen: false,
            ext_top: 0,
            mon_top: 0,
            menubar_px: 42,
        };

        let mut callback_invocations = 0usize;
        let first = claim_and_realign_zoomed_unlocked_with(cand, |target| {
            callback_invocations += 1;
            assert_eq!(target, stubborn_hwnd);
            // `std::sync::Mutex` is non-reentrant: `try_lock().is_ok()` proves on this exact thread
            // that `menubar_appbar_registry()` was released BEFORE invoking external placement APIs!
            assert!(
                menubar_appbar_registry().try_lock().is_ok(),
                "menubar_appbar_registry mutex MUST NOT be held while calling GetWindowPlacement/SetWindowPlacement"
            );
            // Simulate re-entrant UI/callback query acquiring `menubar_appbar_registry()` safely.
            let _ = is_appbar_monitor_fullscreen(0x1001);
            // Simulate a stubborn/hung external window where `SetWindowPlacement` fails (`false`).
            false
        });
        assert!(!first);
        assert_eq!(callback_invocations, 1);

        // Even when placement failed (`false`), 100 subsequent attempts in the same epoch MUST
        // short-circuit with 0 callbacks (strict `<= 1` zero-loop guarantee).
        for _ in 0..100 {
            let again = claim_and_realign_zoomed_unlocked_with(cand, |_| {
                callback_invocations += 1;
                true
            });
            assert!(!again);
        }
        assert_eq!(callback_invocations, 1);

        // TrueFullscreen candidate MUST never claim or invoke placement (strictly 0 callbacks).
        let fs_cand = PreExistingZoomedCandidate {
            hwnd: fullscreen_hwnd,
            topology_epoch: epoch,
            was_zoomed_before_setup: true,
            is_zoomed: true,
            is_true_fullscreen: true,
            ext_top: 0,
            mon_top: 0,
            menubar_px: 42,
        };
        for _ in 0..50 {
            assert!(!claim_and_realign_zoomed_unlocked_with(fs_cand, |_| {
                panic!("TrueFullscreen window must NEVER invoke placement callback");
            }));
        }

        // Cleanup test epoch entry from singleton registry.
        menubar_appbar_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .zoomed_once
            .touched
            .retain(|&(_, ep)| ep != epoch);
    }

    #[test]
    fn zoomed_once_prune_watermark_and_concurrent_epoch_emergency_abort_fence() {
        use std::sync::atomic::AtomicUsize;

        let _explorer_serial = crate::explorer_guard::tests::lock_test_state();

        // 1. Pure `ZoomedPlacementOnceGuard`: pruning older epochs raises `min_valid_epoch`
        //    monotonically so evicted historical epochs can NEVER re-claim!
        let mut guard = ZoomedPlacementOnceGuard::default();
        assert!(guard.try_claim(0x5501, 1));
        assert!(!guard.try_claim(0x5501, 1));
        guard.prune_older_epochs(8);
        assert_eq!(guard.min_valid_epoch(), 8);
        assert!(!guard.was_claimed(0x5501, 1));
        for stale_ep in 0..8 {
            assert!(
                !guard.try_claim(0x5501, stale_ep),
                "pruned historical epoch {stale_ep} (< min_valid_epoch=8) must NEVER re-claim"
            );
            assert!(
                !guard.try_claim(0x5502, stale_ep),
                "even an unseen HWND on pruned historical epoch {stale_ep} must be rejected"
            );
        }
        assert!(guard.try_claim(0x5501, 8));
        assert!(!guard.try_claim(0x5501, 8));

        // 2. Concurrent cross-thread stress: background Step 4 worker running unlocked placement
        //    callbacks while UI thread hammers `WM_DISPLAYCHANGE` epoch transitions, `ABN_POSCHANGED`,
        //    fullscreen monitor updates, `stop_flag`, and `emergency_clear_menubar_appbars()`.
        let base_epoch = 10_000_u64;
        {
            let mut reg = menubar_appbar_registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            reg.topology_epoch = base_epoch;
            reg.active_setup_epoch = base_epoch;
            reg.fullscreen_monitors.clear();
            reg.abn_guard.reset_for_epoch(base_epoch);
        }

        let stop = Arc::new(AtomicBool::new(false));
        let aligned_per_epoch = Arc::new(Mutex::new(HashMap::<(isize, u64), usize>::new()));

        let aligned_worker = Arc::clone(&aligned_per_epoch);
        let stop_worker = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            for step in 0..80_u64 {
                let ep = base_epoch + (step / 8);
                let hwnd = 0x8100_isize + ((step % 4) as isize);
                let cand = PreExistingZoomedCandidate {
                    hwnd,
                    topology_epoch: ep,
                    was_zoomed_before_setup: true,
                    is_zoomed: true,
                    is_true_fullscreen: false,
                    ext_top: 0,
                    mon_top: 0,
                    menubar_px: 28,
                };
                let _ = claim_and_realign_zoomed_for_active_epoch_with(
                    cand,
                    0x2002,
                    false,
                    Some(&stop_worker),
                    |target| {
                        assert!(
                            menubar_appbar_registry().try_lock().is_ok(),
                            "registry mutex must not be held inside Step 4 placement callback"
                        );
                        let mut counts = aligned_worker.lock().unwrap_or_else(|e| e.into_inner());
                        *counts.entry((target, ep)).or_insert(0) += 1;
                        true
                    },
                );
            }
        });

        let ui_churn = thread::spawn(move || {
            for delta in 0..=10_u64 {
                let next_ep = base_epoch + delta;
                {
                    let mut reg = menubar_appbar_registry()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    reg.topology_epoch = next_ep;
                    reg.active_setup_epoch = next_ep;
                    reg.abn_guard.reset_for_epoch(next_ep);
                    reg.zoomed_once
                        .prune_older_epochs(next_ep.saturating_sub(2));
                }
                if delta % 3 == 1 {
                    set_appbar_fullscreen_monitors(&[0x2002]);
                } else {
                    set_appbar_fullscreen_monitors(&[]);
                }
                handle_menubar_abn_poschanged(HWND(0xDEAD_0001 as *mut c_void));
            }
        });

        worker.join().expect("Step 4 worker thread");
        ui_churn.join().expect("UI churn thread");

        {
            let counts = aligned_per_epoch.lock().unwrap_or_else(|e| e.into_inner());
            for (&(hwnd, ep), &n) in counts.iter() {
                assert!(
                    n <= 1,
                    "hwnd=0x{hwnd:x} epoch={ep} aligned {n} times (must be <= 1)"
                );
            }
        }

        // 3. Fullscreen monitor, `stop_flag == true`, and `emergency_clear_menubar_appbars()`
        //    MUST each block Step 4 placement with 0 callbacks!
        let test_ep = base_epoch + 50;
        {
            let mut reg = menubar_appbar_registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            reg.topology_epoch = test_ep;
            reg.active_setup_epoch = test_ep;
            reg.fullscreen_monitors.clear();
            reg.fullscreen_monitors.insert(0x3003);
        }
        let blocked_calls = AtomicUsize::new(0);
        let base_cand = PreExistingZoomedCandidate {
            hwnd: 0x9901,
            topology_epoch: test_ep,
            was_zoomed_before_setup: true,
            is_zoomed: true,
            is_true_fullscreen: false,
            ext_top: 1440,
            mon_top: 1440,
            menubar_px: 28,
        };
        assert!(!claim_and_realign_zoomed_for_active_epoch_with(
            base_cand,
            0x3003,
            false,
            None,
            |_| {
                blocked_calls.fetch_add(1, Ordering::SeqCst);
                true
            }
        ));
        set_appbar_fullscreen_monitors(&[]);

        stop.store(true, Ordering::Release);
        assert!(!claim_and_realign_zoomed_for_active_epoch_with(
            base_cand,
            0x3003,
            false,
            Some(&stop),
            |_| {
                blocked_calls.fetch_add(1, Ordering::SeqCst);
                true
            }
        ));
        stop.store(false, Ordering::Release);

        emergency_clear_menubar_appbars();
        assert!(is_workarea_setup_aborted(test_ep, false, None));
        assert!(!claim_and_realign_zoomed_for_active_epoch_with(
            base_cand,
            0x3003,
            false,
            None,
            |_| {
                blocked_calls.fetch_add(1, Ordering::SeqCst);
                true
            }
        ));
        assert_eq!(blocked_calls.load(Ordering::SeqCst), 0);

        // Restore clean registry state for subsequent tests in the same test binary.
        {
            let mut reg = menubar_appbar_registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            reg.topology_epoch = 0;
            reg.active_setup_epoch = 0;
            reg.zoomed_once = ZoomedPlacementOnceGuard::default();
        }
    }
}
