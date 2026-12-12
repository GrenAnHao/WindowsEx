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
    SetTimer, SetWindowLongPtrW,
};
use windows::core::BOOL;

use super::super::enumerate::{
    DockOrderTracker, DockSnapshot, PinnedShortcut, WindowFilterInput,
    enumerate_taskbar_window_records, get_foreground_info, is_manageable_foreground_window,
    is_taskbar_eligible_window, query_single_taskbar_window_record, read_dwm_cloaked,
    read_window_class, resolve_effective_pid,
};
use super::super::registry::{
    TrackedWindowRecord, WindowLifecycleCallback, WindowLifecycleEvent, WindowRegistry,
    WindowUpsertOutcome,
};
use super::coalescing::{
    GeometryCoalescer, SINGLE_REPROBE_DELAY_MS, SINGLE_REPROBE_TIMER_ID, WinEventFrameCoalescer,
    WindowFlashEvent,
};
use super::hooks::{current_process_id_cached, tracked_window_hwnds};

pub(in super::super) type ChangeCallback = Arc<dyn Fn(&DockSnapshot) + Send + Sync>;
pub(in super::super) type GeometryCallback = Arc<dyn Fn() + Send + Sync>;
pub(in super::super) type ShellChangeCallback = Arc<dyn Fn() + Send + Sync>;
pub(in super::super) type FlashCallback = Arc<dyn Fn(&WindowFlashEvent) + Send + Sync>;

pub(super) struct TrackerCallbacks {
    pub(super) on_change: Option<ChangeCallback>,
    pub(super) on_geometry_change: Option<GeometryCallback>,
    pub(super) on_shell_change: Option<ShellChangeCallback>,
    pub(super) on_flash: Option<FlashCallback>,
    pub(super) on_lifecycle: Option<WindowLifecycleCallback>,
}

pub(in super::super) struct TrackerMutableState {
    pub(in super::super) pinned: Vec<PinnedShortcut>,
    pub(in super::super) registry: WindowRegistry,
    pub(in super::super) order_tracker: DockOrderTracker,
    pub(in super::super) flashing_hwnds: HashSet<isize>,
    pub(in super::super) pending_single_reprobes: HashSet<isize>,
    pub(in super::super) last_emitted_fg_hwnd: isize,
    pub(in super::super) timer_armed: bool,
    pub(in super::super) shell_change_timer_armed: bool,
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
    pub(in super::super) on_lifecycle: Option<WindowLifecycleCallback>,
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
        if crate::window_tracker::enumerate::has_tasklist_deleted_prop(raw) {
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

pub(super) fn emit_lifecycle_event(state: &TrackerWindowState, event: &WindowLifecycleEvent) {
    if let Some(ref cb) = state.on_lifecycle {
        invoke_tracker_callback(|| cb(event));
    }
}

fn resolve_event_effective_pid(raw_hwnd: isize, hint_pid: u32) -> u32 {
    if raw_hwnd == 0 {
        return hint_pid;
    }
    let hwnd = HWND(raw_hwnd as *mut c_void);
    let mut host_pid = hint_pid;
    if host_pid == 0 {
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
        }
    }
    if host_pid == 0 {
        return 0;
    }
    let class_name = read_window_class(hwnd);
    resolve_effective_pid(hwnd, &class_name, host_pid)
}

unsafe fn schedule_single_hwnd_reprobe(
    tracker_hwnd: HWND,
    state: &TrackerWindowState,
    target: isize,
) {
    if target == 0 {
        return;
    }
    state
        .inner
        .borrow_mut()
        .pending_single_reprobes
        .insert(target);
    if unsafe { IsWindow(Some(tracker_hwnd)) }.as_bool() {
        unsafe {
            let _ = SetTimer(
                Some(tracker_hwnd),
                SINGLE_REPROBE_TIMER_ID,
                SINGLE_REPROBE_DELAY_MS,
                None,
            );
        }
    }
}

/// Rebuilds [`DockSnapshot`] strictly from the in-memory [`WindowRegistry`] plus single-window
/// [`get_foreground_info`] — ZERO `EnumWindows`, ZERO `SHGetPropertyStoreForWindow` on other
/// windows.
pub(super) fn rebuild_snapshot_from_registry(state: &TrackerWindowState, notify: bool) {
    let raw_fg = unsafe { GetForegroundWindow() };
    let mut foreground = get_foreground_info();
    if foreground.hwnd == 0
        && !raw_fg.0.is_null()
        && crate::explorer_guard::is_own_process_hwnd(raw_fg)
        && let Ok(prev) = state.snapshot.read()
        && prev.foreground.hwnd != 0
        && is_manageable_foreground_window(prev.foreground.hwnd)
    {
        foreground = prev.foreground.clone();
    }

    // Pre-resolve any uncached `.lnk` shortcuts STRICTLY OUTSIDE `state.inner.borrow_mut()` so
    // COM STA message pumping inside `IPersistFile::Load` / `IShellLinkW::GetPath` can never
    // re-enter `tracker_wnd_proc` while `state.inner` is mutably borrowed.
    let missing_lnks = {
        let inner = state.inner.borrow();
        inner.order_tracker.missing_lnk_paths(&inner.pinned)
    };
    let pre_resolved = if missing_lnks.is_empty() {
        Vec::new()
    } else {
        missing_lnks
            .into_iter()
            .map(|p| {
                let meta = crate::window_tracker::enumerate::resolve_lnk_if_existing(&p);
                (p, meta)
            })
            .collect()
    };

    let apps = {
        let mut inner = state.inner.borrow_mut();
        if !pre_resolved.is_empty() {
            inner.order_tracker.insert_pre_resolved_lnks(pre_resolved);
        }
        let running = inner.registry.running_windows();
        let TrackerMutableState {
            ref pinned,
            ref registry,
            ref mut order_tracker,
            ref mut flashing_hwnds,
            ..
        } = *inner;
        flashing_hwnds.retain(|&raw| registry.contains(raw));
        if foreground.hwnd != 0 {
            flashing_hwnds.remove(&foreground.hwnd);
        }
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

/// Full baseline synchronization populating [`WindowRegistry`] from `EnumWindows` (used ONLY on
/// startup, explicit `refresh_now`, `WM_DISPLAYCHANGE`, queue overflow, or low-frequency 15s
/// reconciliation).
pub(super) fn recompute_full_snapshot(
    state: &TrackerWindowState,
    notify: bool,
    emit_lifecycle_diffs: bool,
) {
    let records = enumerate_taskbar_window_records();
    let (added, removed) = state.inner.borrow_mut().registry.replace_all(records);
    if emit_lifecycle_diffs {
        for rec in &removed {
            emit_lifecycle_event(state, &rec.to_destroyed_event());
        }
        for rec in &added {
            emit_lifecycle_event(state, &rec.to_shown_event());
        }
    }
    rebuild_snapshot_from_registry(state, notify);
}

/// O(1) removal of a destroyed, hidden, or cloaked `target_raw` from [`WindowRegistry`].
/// Returns `true` if the registry changed.
pub(super) fn remove_single_hwnd_from_registry(
    state: &TrackerWindowState,
    target_raw: isize,
    check_app_hidden: bool,
) -> bool {
    if target_raw == 0 {
        return false;
    }
    if check_app_hidden && crate::dock_click::is_hwnd_app_hidden(target_raw) {
        return false;
    }
    let removed = {
        let mut inner = state.inner.borrow_mut();
        inner.flashing_hwnds.remove(&target_raw);
        inner.pending_single_reprobes.remove(&target_raw);
        inner.registry.remove(target_raw)
    };
    if let Some(rec) = removed {
        emit_lifecycle_event(state, &rec.to_destroyed_event());
        true
    } else {
        false
    }
}

/// Applies a freshly queried [`TrackedWindowRecord`] into [`WindowRegistry`] and immediately
/// emits [`WindowLifecycleEvent::Shown`] both on initial discovery (`was_new`) AND whenever an
/// existing window's resolved `(pid, exe_key, aumid_key)` identity changes (e.g. a UWP
/// `ApplicationFrameWindow` resolving from `ApplicationFrameHost.exe` to its hosted `CoreWindow`
/// PID/AUMID after the 60ms single-HWND re-probe).
pub(in super::super) fn apply_single_hwnd_record(
    state: &TrackerWindowState,
    record: TrackedWindowRecord,
) -> WindowUpsertOutcome {
    let shown_event = record.to_shown_event();
    let outcome = state.inner.borrow_mut().registry.upsert_with_identity(record);
    if outcome.was_new || outcome.identity_changed {
        emit_lifecycle_event(state, &shown_event);
    }
    outcome
}

/// Queries ONLY `target_raw` (zero `EnumWindows`) and upserts/removes it in [`WindowRegistry`].
/// Emits `WindowLifecycleEvent::Shown` immediately on first discovery or resolved identity change.
/// Returns `true` if changed.
pub(super) unsafe fn upsert_single_hwnd_in_registry(
    tracker_hwnd: HWND,
    state: &TrackerWindowState,
    target_raw: isize,
) -> bool {
    if target_raw == 0 {
        return false;
    }
    let target = HWND(target_raw as *mut c_void);
    let self_pid = current_process_id_cached();
    match query_single_taskbar_window_record(target, self_pid) {
        Some(record) => {
            let record_pid = record.pid;
            let outcome = apply_single_hwnd_record(state, record);
            if outcome.was_new {
                // UWP `ApplicationFrameWindow` sometimes mounts its child `CoreWindow` a few ms
                // after `EVENT_OBJECT_SHOW`; schedule a single-HWND re-probe for that 1 window.
                let mut host_pid = 0u32;
                unsafe {
                    let _ = GetWindowThreadProcessId(target, Some(&mut host_pid));
                }
                if record_pid == host_pid && read_window_class(target) == "ApplicationFrameWindow" {
                    unsafe { schedule_single_hwnd_reprobe(tracker_hwnd, state, target_raw) };
                }
            }
            outcome.changed
        }
        None => remove_single_hwnd_from_registry(state, target_raw, true),
    }
}

pub(super) fn emit_foreground_changed_if_new(
    state: &TrackerWindowState,
    fg_hwnd: isize,
    hint_pid: u32,
) {
    if fg_hwnd == 0 {
        return;
    }
    let should_emit = {
        let mut inner = state.inner.borrow_mut();
        if inner.last_emitted_fg_hwnd == fg_hwnd {
            false
        } else {
            inner.last_emitted_fg_hwnd = fg_hwnd;
            true
        }
    };
    if should_emit {
        let pid = resolve_event_effective_pid(fg_hwnd, hint_pid);
        emit_lifecycle_event(
            state,
            &WindowLifecycleEvent::ForegroundChanged { hwnd: fg_hwnd, pid },
        );
    }
}
