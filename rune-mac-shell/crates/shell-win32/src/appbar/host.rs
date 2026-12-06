//! Live `MenuBarAppBar` Win32 message-thread lifecycle, window state ownership, and teardown.

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{ABM_NEW, ABM_REMOVE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetMessageW,
    GetWindowLongPtrW, IsWindow, KillTimer, MSG, PostMessageW, RegisterClassExW, SetWindowLongPtrW,
    TranslateMessage, WM_CLOSE, WM_USER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use windows::core::w;

use crate::explorer_guard::{
    are_shell_taskbars_hidden, capture_original_workarea_once, register_appbar_hwnd,
    restore_all_original_workareas, unregister_appbar_hwnd,
};
use crate::{Result, ShellWin32Error};

use super::geometry::AppBarRect;
use super::wnd_proc::{VERIFY_WORKAREA_TIMER_ID, appbar_wnd_proc, apply_top_appbar_position};

pub(super) const WM_APPBAR_CALLBACK: u32 = WM_USER + 0x101;
pub(super) const WM_APPBAR_REPOSITION: u32 = WM_USER + 0x102;

pub(super) static ACTIVE_APPBAR_HWND: AtomicIsize = AtomicIsize::new(0);
pub(super) type GeometryCallback = Arc<dyn Fn(AppBarRect) + Send + Sync>;

#[derive(Default, Clone)]
pub(super) struct AppBarAppliedState {
    pub(super) last_applied_monitors: Vec<(isize, RECT, u32)>,
    pub(super) last_applied_at: Option<Instant>,
}

pub(super) struct AppBarWindowState {
    pub(super) height_dip: u32,
    pub(super) shared_rect: Arc<RwLock<AppBarRect>>,
    pub(super) shared_all_rects: Arc<RwLock<Vec<(isize, AppBarRect)>>>,
    pub(super) shared_all_hwnds: Arc<RwLock<Vec<isize>>>,
    pub(super) on_change: Option<GeometryCallback>,
    pub(super) reposition_pending: Arc<AtomicBool>,
    pub(super) registered: AtomicBool,
    pub(super) in_apply: AtomicBool,
    pub(super) applied: RefCell<AppBarAppliedState>,
    pub(super) top_reset_burst: RefCell<(Option<Instant>, u32)>,
}

pub(super) struct AppBarApplyGuard<'a>(pub(super) &'a AtomicBool);

impl Drop for AppBarApplyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub(super) unsafe fn store_appbar_state(hwnd: HWND, state: Rc<AppBarWindowState>) {
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(state) as isize);
    }
}

pub(super) unsafe fn borrow_appbar_state(hwnd: HWND) -> Option<Rc<AppBarWindowState>> {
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

pub(super) unsafe fn take_appbar_state(hwnd: HWND) -> Option<Rc<AppBarWindowState>> {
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

pub(super) fn invoke_appbar_callback(cb: &GeometryCallback, rect: AppBarRect) {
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

pub(super) fn send_abm_remove_with<R>(hwnd: HWND, abm_remove: R)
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

pub(super) unsafe fn destroy_appbar_hwnd_and_reclaim_state(hwnd: HWND) {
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
pub(super) fn run_appbar_thread_with_abm_new<F>(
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
pub(super) fn run_appbar_thread_with_abm_ops<F, R>(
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