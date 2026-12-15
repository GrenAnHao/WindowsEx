//! `WindowTracker` public lifecycle handle and background Win32 message-pump thread.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::HWND;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    CSIDL_BITBUCKET, SHCNE_ATTRIBUTES, SHCNE_CREATE, SHCNE_DELETE, SHCNE_FREESPACE, SHCNE_MKDIR,
    SHCNE_RENAMEFOLDER, SHCNE_RENAMEITEM, SHCNE_RMDIR, SHCNE_UPDATEDIR, SHCNE_UPDATEIMAGE,
    SHCNE_UPDATEITEM, SHCNRF_NewDelivery, SHCNRF_ShellLevel, SHChangeNotifyDeregister,
    SHChangeNotifyEntry, SHChangeNotifyRegister, SHGetSpecialFolderLocation,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DeregisterShellHookWindow, DestroyWindow, DispatchMessageW,
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE,
    EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MENUPOPUPSTART, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, GetMessageW, IsWindow, KillTimer, MSG,
    PostMessageW, RegisterClassExW, RegisterShellHookWindow, RegisterWindowMessageW, SetTimer,
    TranslateMessage, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CLOSE, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{BOOL, w};

use crate::raii::OwnedCoTaskMemPtr;
use crate::{ComGuard, Result, ShellWin32Error};

use super::super::enumerate::{DockOrderTracker, DockSnapshot, ForegroundInfo};
use super::super::registry::{WindowLifecycleCallback, WindowLifecycleEvent, WindowRegistry};
use super::coalescing::{
    FRAME_COALESCE_TIMER_ID, GEOMETRY_TIMER_ID, GeometryCoalescer, LOW_FREQ_RECONCILE_MS,
    RECONCILE_TIMER_ID, REFRESH_TIMER_ID, SHELL_CHANGE_FOLLOWUP_TIMER_ID, SHELL_CHANGE_TIMER_ID,
    SINGLE_REPROBE_TIMER_ID, WM_TRACKER_REFRESH, WM_TRACKER_SHELL_CHANGE, WinEventFrameCoalescer,
    WindowFlashEvent,
};
use super::hooks::{
    CACHED_FG_ROOT_HWND, WINDOW_MOVESIZE_ACTIVE, WINDOW_MOVESIZE_HWND, current_process_id_cached,
    reset_tracker_global_flags, tracker_hwnd_slot, win_event_proc,
};
use super::state::{
    ChangeCallback, FlashCallback, GeometryCallback, ShellChangeCallback, TrackerCallbacks,
    TrackerMutableState, TrackerWindowState, recompute_full_snapshot, store_tracker_state,
    take_tracker_state,
};
use super::wnd_proc::tracker_wnd_proc;

/// Live background tracker that listens to Win32 `SHELLHOOK` (`RegisterShellHookWindow`),
/// `SHChangeNotifyRegister` (live Recycle Bin / shell namespace updates), and `SetWinEventHook`
/// (`EVENT_SYSTEM_FOREGROUND`, `EVENT_OBJECT_CREATE`/`DESTROY`/`SHOW`/`HIDE`,
/// `EVENT_OBJECT_NAMECHANGE`, `EVENT_OBJECT_CLOAKED`/`UNCLOAKED`, `EVENT_SYSTEM_MOVESIZEEND`,
/// `EVENT_SYSTEM_MINIMIZESTART`/`END`, `EVENT_OBJECT_LOCATIONCHANGE`) and maintains an up-to-date
/// [`DockSnapshot`].
pub struct WindowTracker {
    pub(in super::super) hwnd: isize,
    snapshot: Arc<RwLock<DockSnapshot>>,
    refresh_pending: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl WindowTracker {
    /// Starts the background Shell Hook + WinEvent tracker thread.
    pub fn start() -> Result<Self> {
        Self::start_internal(None, None, None, None, None)
    }

    /// Starts the background tracker thread and invokes `on_change` whenever the
    /// live window list or foreground app changes.
    pub fn start_with_callback<F>(on_change: F) -> Result<Self>
    where
        F: Fn(&DockSnapshot) + Send + Sync + 'static,
    {
        Self::start_internal(Some(Arc::new(on_change)), None, None, None, None)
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
            None,
        )
    }

    /// Starts the background tracker thread with all callbacks including first-millisecond
    /// incremental [`WindowLifecycleEvent`] notifications (`on_lifecycle`) for newly shown,
    /// destroyed, and foreground-changed windows.
    pub fn start_with_lifecycle_callbacks<F, G, H, K, L>(
        on_change: F,
        on_geometry_change: G,
        on_shell_change: H,
        on_flash: K,
        on_lifecycle: L,
    ) -> Result<Self>
    where
        F: Fn(&DockSnapshot) + Send + Sync + 'static,
        G: Fn() + Send + Sync + 'static,
        H: Fn() + Send + Sync + 'static,
        K: Fn(&WindowFlashEvent) + Send + Sync + 'static,
        L: Fn(&WindowLifecycleEvent) + Send + Sync + 'static,
    {
        Self::start_internal(
            Some(Arc::new(on_change)),
            Some(Arc::new(on_geometry_change)),
            Some(Arc::new(on_shell_change)),
            Some(Arc::new(on_flash)),
            Some(Arc::new(on_lifecycle)),
        )
    }

    fn start_internal(
        on_change: Option<ChangeCallback>,
        on_geometry_change: Option<GeometryCallback>,
        on_shell_change: Option<ShellChangeCallback>,
        on_flash: Option<FlashCallback>,
        on_lifecycle: Option<WindowLifecycleCallback>,
    ) -> Result<Self> {
        let snapshot = Arc::new(RwLock::new(DockSnapshot::default()));
        let snap_clone = Arc::clone(&snapshot);
        let refresh_pending = Arc::new(AtomicBool::new(false));
        let refresh_clone = Arc::clone(&refresh_pending);
        let (tx, rx) = mpsc::sync_channel::<Result<isize>>(1);
        let callbacks = TrackerCallbacks {
            on_change,
            on_geometry_change,
            on_shell_change,
            on_flash,
            on_lifecycle,
        };

        let join_handle = thread::Builder::new()
            .name("shell-win32-window-tracker".into())
            .spawn(move || {
                run_tracker_thread(snap_clone, callbacks, refresh_clone, tx);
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

fn create_tracker_host_window() -> Result<HWND> {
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
    match unsafe {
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
        Ok(h) if !h.0.is_null() => Ok(h),
        Ok(_) => Err(ShellWin32Error::InvalidState(
            "CreateWindowExW returned null HWND".into(),
        )),
        Err(e) => Err(ShellWin32Error::win32("CreateWindowExW(Tracker)", e)),
    }
}

fn install_win_event_hooks() -> [HWINEVENTHOOK; 8] {
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let ranges = [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
        (EVENT_SYSTEM_MENUPOPUPSTART, EVENT_SYSTEM_MENUPOPUPSTART),
    ];
    let mut hooks = [HWINEVENTHOOK::default(); 8];
    for (slot, (min_ev, max_ev)) in hooks.iter_mut().zip(ranges) {
        *slot = unsafe {
            SetWinEventHook(min_ev, max_ev, None, Some(win_event_proc), 0, 0, flags)
        };
    }
    hooks
}

fn cleanup_tracker_thread(
    hwnd: HWND,
    hooks: [HWINEVENTHOOK; 8],
    shell_notify_id: u32,
    shell_hook_registered: bool,
    raw_hwnd: isize,
) {
    // Cleanup hooks, timers, and shell registrations BEFORE destroying `hwnd` so
    // `DeregisterShellHookWindow(hwnd)` and `GetWindowLongPtrW(hwnd, GWLP_USERDATA)` operate on a
    // live window handle and `Rc<TrackerWindowState>` is deterministically freed.
    unsafe {
        for hook in hooks {
            if !hook.0.is_null() {
                let _ = UnhookWinEvent(hook);
            }
        }
        let _ = KillTimer(Some(hwnd), RECONCILE_TIMER_ID);
        let _ = KillTimer(Some(hwnd), SINGLE_REPROBE_TIMER_ID);
        let _ = KillTimer(Some(hwnd), FRAME_COALESCE_TIMER_ID);
        let _ = KillTimer(Some(hwnd), SHELL_CHANGE_FOLLOWUP_TIMER_ID);
        let _ = KillTimer(Some(hwnd), REFRESH_TIMER_ID);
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
        reset_tracker_global_flags();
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
    crate::tray::release_thread_tray_uia();
}

fn run_tracker_thread(
    snapshot: Arc<RwLock<DockSnapshot>>,
    callbacks: TrackerCallbacks,
    refresh_pending: Arc<AtomicBool>,
    tx: mpsc::SyncSender<Result<isize>>,
) {
    let TrackerCallbacks {
        on_change,
        on_geometry_change,
        on_shell_change,
        on_flash,
        on_lifecycle,
    } = callbacks;
    let _com = ComGuard::init_sta();
    let hwnd = match create_tracker_host_window() {
        Ok(h) => h,
        Err(err) => {
            let _ = tx.send(Err(err));
            return;
        }
    };

    let wm_shellhook = unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) };
    let shell_hook_registered = unsafe { RegisterShellHookWindow(hwnd) }.as_bool();
    let want_shell_notify = on_shell_change.is_some();

    let pinned = crate::dock_store::PinStore::load_or_seed().pins().to_vec();
    reset_tracker_global_flags();
    let state = Rc::new(TrackerWindowState {
        wm_shellhook,
        snapshot,
        on_change,
        on_geometry_change,
        on_shell_change,
        on_flash,
        on_lifecycle,
        refresh_pending,
        inner: RefCell::new(TrackerMutableState {
            pinned,
            registry: WindowRegistry::new(),
            order_tracker: DockOrderTracker::new(),
            flashing_hwnds: HashSet::new(),
            pending_single_reprobes: HashSet::new(),
            last_emitted_fg_hwnd: 0,
            timer_armed: false,
            shell_change_timer_armed: false,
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
        let fg = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        if !fg.0.is_null() {
            let mut fg_pid = 0u32;
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
                    fg,
                    Some(&mut fg_pid),
                );
            }
            if fg_pid != 0 && fg_pid != current_process_id_cached() {
                CACHED_FG_ROOT_HWND.store(fg.0 as isize, Ordering::Release);
            }
        }
        let mut slot = tracker_hwnd_slot().lock().unwrap_or_else(|e| e.into_inner());
        *slot = raw_hwnd;
    }

    let hooks = install_win_event_hooks();

    // Perform initial synchronous baseline scan into `WindowRegistry` before signalling readiness,
    // arm the low-frequency reconciliation timer (15s), then drop the local strong count so
    // `GWLP_USERDATA` holds the sole steady-state `Rc<TrackerWindowState>`.
    recompute_full_snapshot(&state, false, false);
    unsafe {
        let _ = SetTimer(Some(hwnd), RECONCILE_TIMER_ID, LOW_FREQ_RECONCILE_MS, None);
    }
    drop(state);
    let _ = tx.send(Ok(raw_hwnd));

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    cleanup_tracker_thread(hwnd, hooks, shell_notify_id, shell_hook_registered, raw_hwnd);
}
