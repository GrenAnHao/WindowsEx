//! Tracker per-window state storage (`GWLP_USERDATA`), liveness check, and snapshot recomputation.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, RwLock};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE, GWLP_USERDATA, GetAncestor, GetForegroundWindow,
    GetWindow, GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    SetWindowLongPtrW,
};
use windows::core::BOOL;

use super::super::enumerate::{
    DockOrderTracker, DockSnapshot, PinnedShortcut, WindowFilterInput, enumerate_taskbar_windows,
    get_foreground_info, is_manageable_foreground_window, is_taskbar_eligible_window,
    read_dwm_cloaked, read_window_class,
};
use super::coalescing::{GeometryCoalescer, WinEventFrameCoalescer, WindowFlashEvent};
use super::hooks::tracked_window_hwnds;

pub(in super::super) type ChangeCallback = Arc<dyn Fn(&DockSnapshot) + Send + Sync>;
pub(in super::super) type GeometryCallback = Arc<dyn Fn() + Send + Sync>;
pub(in super::super) type ShellChangeCallback = Arc<dyn Fn() + Send + Sync>;
pub(in super::super) type FlashCallback = Arc<dyn Fn(&WindowFlashEvent) + Send + Sync>;

pub(in super::super) struct TrackerMutableState {
    pub(in super::super) pinned: Vec<PinnedShortcut>,
    pub(in super::super) order_tracker: DockOrderTracker,
    pub(in super::super) flashing_hwnds: HashSet<isize>,
    pub(in super::super) timer_armed: bool,
    pub(in super::super) shell_change_timer_armed: bool,
    pub(in super::super) lifecycle_timer_armed: bool,
    pub(in super::super) lifecycle_trailing_dirty: bool,
    pub(in super::super) frame_coalescer: WinEventFrameCoalescer,
    pub(in super::super) geometry_coalescer: GeometryCoalescer,
    pub(in super::super) last_geometry_rects: HashMap<isize, (i32, i32, i32, i32)>,
}

pub(in super::super) struct TrackerWindowState {
    pub(in super::super) wm_shellhook: u32,
    pub(in super::super) snapshot: Arc<RwLock<DockSnapshot>>,
    pub(in super::super) on_change: Option<ChangeCallback>,
    pub(in super::super) on_geometry_change: Option<GeometryCallback>,
    pub(in super::super) on_shell_change: Option<ShellChangeCallback>,
    pub(in super::super) on_flash: Option<FlashCallback>,
    pub(in super::super) refresh_pending: Arc<AtomicBool>,
    pub(in super::super) inner: RefCell<TrackerMutableState>,
}

pub(in super::super) unsafe fn store_tracker_state(hwnd: HWND, state: Rc<TrackerWindowState>) {
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(state) as isize);
    }
}

pub(super) unsafe fn borrow_tracker_state(hwnd: HWND) -> Option<Rc<TrackerWindowState>> {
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

pub(super) unsafe fn take_tracker_state(hwnd: HWND) -> Option<Rc<TrackerWindowState>> {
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

pub(super) fn invoke_tracker_callback<F: FnOnce()>(f: F) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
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

pub(in super::super) fn needs_liveness_rescan(snapshot: &RwLock<DockSnapshot>) -> bool {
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

pub(super) fn recompute_snapshot(state: &TrackerWindowState, notify: bool) {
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
