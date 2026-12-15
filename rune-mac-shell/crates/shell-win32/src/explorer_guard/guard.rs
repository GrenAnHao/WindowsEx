use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateDIBSection,
    DIB_RGB_COLORS, GdiFlush, HALFTONE, HGDIOBJ, SRCCOPY, SetStretchBltMode, StretchBlt,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetClassNameW, GetWindowRect, SPI_GETDESKWALLPAPER,
    SW_HIDE, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowPos, ShowWindowAsync,
    SystemParametersInfoW,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::raii::{OwnedCompatDc, OwnedHBitmap, OwnedScreenDc, SelectedGdiObject};
use crate::{Result, utf16_slice_to_string};

use super::tray_cloak::{
    cloak_tray_hwnd_transparent, drain_all_cloaked_tray_baselines_and_restore,
    hide_tray_window_async, hide_tray_window_nonblocking,
};
use super::tray_guard::{
    TaskbarKeepHiddenGuard, clear_tracked_tray_hwnds, is_explorer_exe_hwnd, is_own_process_hwnd,
    is_tray_window_class, is_valid_explorer_tray_hwnd, mark_autohide_settled,
    record_tracked_tray_hwnd, shell_owner_pid, snapshot_tracked_tray_hwnds,
};
use super::workarea::{
    HID_SHELL_WINDOWS, HOOKS_INSTALLED, capture_original_workarea_once, console_ctrl_handler,
    emergency_restore_all, push_unique, refresh_maximized_windows,
    refresh_maximized_windows_on_monitor, register_hidden_hwnd, registry,
    restore_all_original_workareas, restore_original_tray_state, restore_single_hwnd,
    unregister_hidden_hwnd,
};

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
                crate::crash_report::record_panic_to_crash_log(panic_info);
                emergency_restore_all();
                prev_hook(panic_info);
            }));

            crate::crash_report::install_unhandled_exception_filter();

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
            let mut tracked_listviews = Vec::with_capacity(1);
            hide_desktop_listview_and_track(listview, &mut tracked_listviews);
            let mut inner = guard.inner.lock().unwrap_or_else(|e| e.into_inner());
            for raw in tracked_listviews {
                push_unique(&mut inner.hidden_hwnds, raw);
            }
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

    pub(super) fn hide_taskbars_with_finder<F>(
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
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.restored || inner.taskbars_hidden {
                return false;
            }
            inner.taskbars_hidden = true;
        }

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
            if raw != 0 {
                record_tracked_tray_hwnd(raw);
                register_hidden_hwnd(raw);
            }
        }
        HID_SHELL_WINDOWS.store(true, Ordering::Release);

        // Pass 1: Synchronously apply `WS_EX_LAYERED | WS_EX_TRANSPARENT` + `LWA_ALPHA = 0` across
        // ALL primary and secondary taskbars so every monitor vanishes in the same DWM frame.
        for &raw in &trays {
            if raw != 0 {
                let _ = cloak_tray_hwnd_transparent(HWND(raw as *mut c_void));
            }
        }

        // Pass 2: Hide windows without blocking the UI thread on cross-process synchronous
        // `ShowWindow(SW_HIDE)` when the background keep-hidden guard thread is active.
        let mut hidden_trays = Vec::with_capacity(trays.len());
        for raw in trays.iter().copied() {
            if raw == 0 || hidden_trays.contains(&raw) {
                continue;
            }
            hidden_trays.push(raw);
            let hwnd = HWND(raw as *mut c_void);
            if start_guard_thread {
                hide_tray_window_nonblocking(hwnd);
            } else {
                hide_tray_window_async(hwnd);
            }
        }

        let mut started_guard = if start_guard_thread {
            match TaskbarKeepHiddenGuard::start_async(enable_autohide && !trays.is_empty()) {
                Ok(guard) => Some(guard),
                Err(err) => {
                    eprintln!("[shell-win32] warning: TaskbarKeepHiddenGuard failed: {err}");
                    None
                }
            }
        } else {
            None
        };

        let raced_with_restore = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.restored {
                inner.taskbars_hidden = false;
                true
            } else {
                for raw in &hidden_trays {
                    push_unique(&mut inner.hidden_hwnds, *raw);
                }
                if let Some(guard) = started_guard.take() {
                    inner.tray_guard = Some(guard);
                }
                false
            }
        };
        if raced_with_restore {
            HID_SHELL_WINDOWS.store(false, Ordering::Release);
            mark_autohide_settled(true);
            if let Some(mut guard) = started_guard {
                guard.stop();
            }
            clear_tracked_tray_hwnds();
            restore_original_tray_state();
            drain_all_cloaked_tray_baselines_and_restore();
            for raw in hidden_trays {
                unregister_hidden_hwnd(raw);
                restore_single_hwnd(raw);
            }
            return false;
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
        let tracked_trays = if self.hide_taskbar && was_taskbars_hidden {
            HID_SHELL_WINDOWS.store(false, Ordering::Release);
            mark_autohide_settled(true);
            if let Some(mut guard) = tray_guard {
                guard.stop();
            }
            let snap = snapshot_tracked_tray_hwnds();
            clear_tracked_tray_hwnds();
            snap
        } else {
            Vec::new()
        };

        // Ensure original tray auto-hide state and original layered styles are restored BEFORE
        // showing Shell_TrayWnd / Shell_SecondaryTrayWnd so Explorer reclaims geometry cleanly.
        restore_original_tray_state();
        drain_all_cloaked_tray_baselines_and_restore();

        for &raw in &hidden_hwnds {
            unregister_hidden_hwnd(raw);
            restore_single_hwnd(raw);
        }
        let _ = crate::dock_click::restore_all_app_hidden_windows();
        if self.hide_taskbar && was_taskbars_hidden {
            let mut tray_extras = find_all_tray_hwnds();
            for raw in tracked_trays {
                if !hidden_hwnds.contains(&raw) {
                    push_unique(&mut tray_extras, raw);
                }
            }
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

fn hide_desktop_listview_and_track(raw: isize, local: &mut Vec<isize>) {
    if raw == 0 || local.contains(&raw) {
        return;
    }
    // Desktop `SysListView32` is a `WS_CHILD` of `SHELLDLL_DefView`; never apply top-level
    // `WS_EX_LAYERED` cloaking to it, and register BEFORE hiding so crashes still restore it.
    register_hidden_hwnd(raw);
    local.push(raw);
    let hwnd = HWND(raw as *mut c_void);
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
    }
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

