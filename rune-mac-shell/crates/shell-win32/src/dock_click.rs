//! Pure & Win32 Dock Click, Modifier Matrix, App Hide/Unhide, and File Drop Handling.
//!
//! Models macOS Sequoia / Tahoe Dock click behavior cleanly via [`decide_dock_click`] and
//! [`execute_dock_click`] over [`WindowActionOps`], allowing deterministic unit & spec testing
//! without requiring live OS windows while providing [`Win32WindowActionOps`] for runtime use.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Shell::{SEE_MASK_DEFAULT, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, GetWindowThreadProcessId, HWND_TOP, IsHungAppWindow,
    IsIconic, IsWindow, IsWindowVisible, PostMessageW, SC_RESTORE, SW_HIDE, SW_RESTORE, SW_SHOW,
    SW_SHOWNORMAL, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetWindowPos, ShowWindow, ShowWindowAsync, WM_SYSCOMMAND,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::controls::reveal_in_explorer as win32_reveal_in_explorer;
use crate::explorer_guard::{
    ExplorerGuard, register_hidden_hwnd, unregister_hidden_hwnd,
};
use crate::window_tracker::{activate_non_minimized_hwnd, focus_window_hwnd};
use crate::{ComGuard, Result, ShellWin32Error};

// ---------------------------------------------------------------------------
// Per-App Hidden Windows Registry (Alt+Click Hide / Hide Others)
// ---------------------------------------------------------------------------

type HiddenAppWindowsMap = HashMap<String, Vec<(isize, Instant)>>;

static HIDDEN_APPS_REGISTRY: OnceLock<Mutex<HiddenAppWindowsMap>> = OnceLock::new();

fn hidden_apps_map() -> &'static Mutex<HiddenAppWindowsMap> {
    HIDDEN_APPS_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn normalize_app_key(app_id: &str) -> String {
    app_id.trim().to_ascii_lowercase()
}

/// Records `hwnds` as hidden for `app_id` and registers them with `explorer_guard` so
/// panic, Ctrl+C, escape hotkey, or normal exit always restores them.
pub fn record_app_hidden_hwnds(app_id: &str, hwnds: &[isize]) {
    let key = normalize_app_key(app_id);
    if key.is_empty() || hwnds.is_empty() {
        return;
    }
    ExplorerGuard::install_panic_and_ctrlc_hooks();
    let now = Instant::now();
    let mut map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(key).or_default();
    for &raw in hwnds {
        if raw != 0 {
            register_hidden_hwnd(raw);
            if let Some(existing) = entry.iter_mut().find(|(h, _)| *h == raw) {
                existing.1 = now;
            } else {
                entry.push((raw, now));
            }
        }
    }
}

/// Removes `hwnds` from the per-app hidden tracker and `explorer_guard` restoration list.
pub fn clear_app_hidden_hwnds(hwnds: &[isize]) {
    if hwnds.is_empty() {
        return;
    }
    let mut map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
    for &raw in hwnds {
        unregister_hidden_hwnd(raw);
    }
    map.retain(|_, list| {
        list.retain(|(h, _)| !hwnds.contains(h));
        !list.is_empty()
    });
}

/// Evicts any `!IsWindow` HWNDs (and HWNDs re-shown externally once `ShowWindowAsync(SW_HIDE)`
/// has settled `>= 350ms`) from `HIDDEN_APPS_REGISTRY` and `RestoreRegistry::hidden_hwnds`.
pub fn prune_dead_app_hidden_hwnds() -> usize {
    let mut map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
    if map.is_empty() {
        return 0;
    }
    let mut evicted = Vec::new();
    map.retain(|_, list| {
        list.retain(|&(raw, recorded_at)| {
            let h = HWND(raw as *mut _);
            let alive = raw != 0 && unsafe { IsWindow(Some(h)) }.as_bool();
            let externally_reshown = alive
                && recorded_at.elapsed() >= Duration::from_millis(350)
                && unsafe { IsWindowVisible(h) }.as_bool();
            let keep = alive && !externally_reshown;
            if !keep {
                evicted.push(raw);
            }
            keep
        });
        !list.is_empty()
    });
    for raw in &evicted {
        unregister_hidden_hwnd(*raw);
    }
    evicted.len()
}

/// Returns all currently tracked app-hidden HWNDs for `app_id`.
pub fn hidden_app_hwnds(app_id: &str) -> Vec<isize> {
    let key = normalize_app_key(app_id);
    if key.is_empty() {
        return Vec::new();
    }
    let map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
    map.get(&key)
        .map(|list| list.iter().map(|&(h, _)| h).collect())
        .unwrap_or_default()
}

/// Returns `true` if `hwnd` is currently hidden via `Alt+Click` or `Hide Others`.
pub fn is_hwnd_app_hidden(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
    map.values()
        .any(|list| list.iter().any(|&(h, _)| h == hwnd))
}

/// Returns all HWNDs currently hidden across all apps.
pub fn all_hidden_app_hwnds() -> Vec<isize> {
    let map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    for list in map.values() {
        for &(raw, _) in list {
            if !out.contains(&raw) {
                out.push(raw);
            }
        }
    }
    out
}

/// Restores (`SW_SHOW`) all windows currently hidden by `Alt+Click` / `Hide Others` and clears
/// the tracker. Invoked by [`crate::explorer_guard::emergency_restore_all`] and guard teardown.
pub fn restore_all_app_hidden_windows() -> usize {
    let drained: Vec<isize> = {
        let mut map = hidden_apps_map().lock().unwrap_or_else(|e| e.into_inner());
        let mut all = Vec::new();
        for (_, list) in map.drain() {
            for (raw, _) in list {
                if raw != 0 && !all.contains(&raw) {
                    all.push(raw);
                }
            }
        }
        all
    };

    let mut restored = 0usize;
    for raw in drained {
        unregister_hidden_hwnd(raw);
        let hwnd = HWND(raw as *mut c_void);
        if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            restored += 1;
        }
    }
    restored
}

// ---------------------------------------------------------------------------
// Pure Dock Click State Machine Types
// ---------------------------------------------------------------------------

/// Modifier keys held during a Dock icon click.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DockModifiers {
    pub alt: bool,
    pub ctrl: bool,
    pub win: bool,
    pub shift: bool,
}

/// Single window descriptor belonging to an app for pure Dock click evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockWindowInfo {
    pub hwnd: isize,
    pub is_minimized: bool,
    pub is_hidden: bool,
    pub last_active_seq: u64,
    pub last_minimized_seq: u64,
}

impl DockWindowInfo {
    #[inline]
    pub const fn new(hwnd: isize) -> Self {
        Self {
            hwnd,
            is_minimized: false,
            is_hidden: false,
            last_active_seq: 0,
            last_minimized_seq: 0,
        }
    }
}

/// Windows belonging to another running normal app (used for `Hide Others` / `SingleAppFocus`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherAppWindows {
    pub app_id: String,
    pub windows: Vec<DockWindowInfo>,
}

/// Complete input snapshot for evaluating a Dock icon click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockClickInput {
    pub app_id: String,
    pub exe_path: Option<PathBuf>,
    pub launch_path: Option<PathBuf>,
    pub is_running: bool,
    pub is_foreground_app: bool,
    /// Z-ordered front-to-back windows of the clicked app.
    pub windows: Vec<DockWindowInfo>,
    /// Z-ordered front-to-back windows of the previously active app (for `Alt + Click` on foreground).
    pub previous_app_windows: Vec<DockWindowInfo>,
    /// Visible windows of all other running normal apps (for `Ctrl/Win + Alt + Click`).
    pub other_apps_windows: Vec<OtherAppWindows>,
    pub modifiers: DockModifiers,
    pub launch_anim_enabled: bool,
}

impl Default for DockClickInput {
    fn default() -> Self {
        Self {
            app_id: String::new(),
            exe_path: None,
            launch_path: None,
            is_running: false,
            is_foreground_app: false,
            windows: Vec::new(),
            previous_app_windows: Vec::new(),
            other_apps_windows: Vec::new(),
            modifiers: DockModifiers::default(),
            launch_anim_enabled: true,
        }
    }
}

impl DockClickInput {
    /// Returns the preferred launch target (`launch_path` when it exists or is a shell URI,
    /// automatically falling back to an existing `exe_path` if a pinned `.lnk` was deleted).
    pub fn effective_launch_path(&self) -> Option<&Path> {
        let is_usable = |p: &Path| -> bool {
            let s = p.to_string_lossy();
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return false;
            }
            let is_virtual = trimmed.contains(':') && !p.is_absolute();
            is_virtual || p.exists()
        };
        if let Some(lp) = self.launch_path.as_deref()
            && is_usable(lp)
        {
            return Some(lp);
        }
        if let Some(ep) = self.exe_path.as_deref()
            && is_usable(ep)
        {
            return Some(ep);
        }
        self.launch_path.as_deref().or(self.exe_path.as_deref())
    }

    /// Returns the preferred filesystem path to reveal in Explorer (`exe_path`, falling back to `launch_path`).
    pub fn effective_reveal_path(&self) -> Option<&Path> {
        if let Some(ep) = self.exe_path.as_deref()
            && ep.exists()
        {
            return Some(ep);
        }
        if let Some(lp) = self.launch_path.as_deref()
            && lp.exists()
        {
            return Some(lp);
        }
        self.exe_path.as_deref().or(self.launch_path.as_deref())
    }
}

/// Pure decision produced by [`decide_dock_click`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockClickAction {
    /// Branch A: App is not running -> launch executable/shortcut.
    LaunchApp {
        path: Option<PathBuf>,
        should_bounce: bool,
    },
    /// Branch B (background): App is running and has `>= 1` unminimized window -> unhide any
    /// app-hidden windows, bring all unminimized windows to front preserving relative Z-order,
    /// and focus `focus_hwnd`. Never restores or touches already minimized windows.
    ActivateAppPreservingZOrder {
        unhide_hwnds: Vec<isize>,
        z_order_back_to_front: Vec<isize>,
        focus_hwnd: isize,
    },
    /// Branch B (foreground plain click): App is already foreground with visible unminimized
    /// windows -> collapse/minimize its visible windows into the Dock.
    MinimizeForegroundApp {
        primary_hwnd: isize,
        all_hwnds: Vec<isize>,
    },
    /// Branch B (`SingleAppFocus` / `Alt` on foreground): stay front without minimizing.
    ReopenForegroundNoOp { front_hwnd: Option<isize> },
    /// Branch C: App is running and ALL existing windows are `IsIconic` minimized ->
    /// restore and focus ONLY the single most recently minimized window.
    RestoreMostRecentlyMinimized { hwnd: isize },
    /// Branch D: App is running with 0 top-level windows -> reopen/launch main window.
    ReopenEmptyRunningApp {
        path: Option<PathBuf>,
        should_bounce: bool,
    },
    /// `Ctrl/Win + Click` (without `Alt`): reveal executable/shortcut in Explorer.
    RevealInExplorer { path: Option<PathBuf> },
    /// `Alt + Click` on the currently foreground app: hide its visible windows and switch to
    /// the previously active app.
    HideForegroundAndSwitchPrevious {
        app_id: String,
        hide_hwnds: Vec<isize>,
        previous_unhide_hwnds: Vec<isize>,
        previous_z_order_back_to_front: Vec<isize>,
        previous_focus_hwnd: Option<isize>,
    },
    /// `Ctrl/Win + Alt + Click`: activate/restore/launch target app AND hide all other normal apps.
    SingleAppFocus {
        target_action: Box<DockClickAction>,
        hide_others: Vec<(String, Vec<isize>)>,
    },
}

/// Execution summary returned by [`execute_dock_click`] for diagnostics & verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockClickOutcome {
    pub action: DockClickAction,
    pub should_bounce: bool,
    pub minimized_calls: usize,
    pub cycled_calls: usize,
    pub restored_hwnds: Vec<isize>,
    pub hidden_hwnds: Vec<isize>,
    pub unhidden_hwnds: Vec<isize>,
    pub z_ordered_hwnds: Vec<isize>,
    pub focused_hwnd: Option<isize>,
    pub launched_path: Option<PathBuf>,
    pub revealed_path: Option<PathBuf>,
}

/// Reason why [`restore_minimized_window_atomic_with`] fell back from
/// `PostMessageW(WM_SYSCOMMAND, SC_RESTORE)` to single `ShowWindowAsync(SW_RESTORE)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreFallbackReason {
    /// `PostMessageW(hwnd, WM_SYSCOMMAND, SC_RESTORE, 0)` returned an explicit error (e.g. UIPI
    /// `ERROR_ACCESS_DENIED` or full message queue).
    PostMessageFailed,
    /// `IsHungAppWindow(hwnd)` reported the target window's message queue is hung.
    HungWindow,
}

/// Outcome of executing the single-command atomic window restore sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomicRestoreOutcome {
    /// Window was already non-minimized (`IsIconic == false`): activated without sending any
    /// `SC_RESTORE` or `SW_RESTORE` command.
    AlreadyRestoredFocused,
    /// Sent a single `PostMessageW(hwnd, WM_SYSCOMMAND, SC_RESTORE, 0)` after
    /// `AllowSetForegroundWindow(owner_pid)` with zero `ShowWindow`/`ShowWindowAsync` calls.
    SysCommandRestore,
    /// Fell back to a single `ShowWindowAsync(hwnd, SW_RESTORE)` strictly because
    /// `IsHungAppWindow(hwnd)` was true or `PostMessageW` failed (never firing both).
    FallbackShowWindowAsync { reason: RestoreFallbackReason },
}

/// Single-step mockable Win32 hook trait for deterministic unit testing of the atomic window
/// restore sequence (`IsIconic` -> `AllowSetForegroundWindow` -> single `PostMessageW(SC_RESTORE)`
/// -> strict error/hung fallback `ShowWindowAsync(SW_RESTORE)`).
pub trait AtomicRestoreOps {
    fn is_window(&self, hwnd: isize) -> bool;
    fn is_iconic(&self, hwnd: isize) -> bool;
    fn window_owner_pid(&self, hwnd: isize) -> u32;
    fn is_hung_app_window(&self, hwnd: isize) -> bool;
    fn allow_set_foreground_window(&mut self, owner_pid: u32) -> bool;
    fn post_syscommand_restore(&mut self, hwnd: isize) -> Result<()>;
    fn show_window_async_restore(&mut self, hwnd: isize) -> Result<()>;
    fn activate_non_minimized_window(&mut self, hwnd: isize) -> Result<()>;
}

/// Production Win32 implementation of [`AtomicRestoreOps`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32AtomicRestoreOps;

impl AtomicRestoreOps for Win32AtomicRestoreOps {
    fn is_window(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut c_void))) }.as_bool()
    }

    fn is_iconic(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsIconic(HWND(hwnd as *mut c_void)) }.as_bool()
    }

    fn window_owner_pid(&self, hwnd: isize) -> u32 {
        if hwnd == 0 {
            return 0;
        }
        let mut pid = 0u32;
        unsafe {
            let _ = GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid));
        }
        pid
    }

    fn is_hung_app_window(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsHungAppWindow(HWND(hwnd as *mut c_void)) }.as_bool()
    }

    fn allow_set_foreground_window(&mut self, owner_pid: u32) -> bool {
        let target_pid = if owner_pid != 0 { owner_pid } else { ASFW_ANY };
        unsafe { AllowSetForegroundWindow(target_pid) }.is_ok()
    }

    fn post_syscommand_restore(&mut self, hwnd: isize) -> Result<()> {
        unsafe {
            PostMessageW(
                Some(HWND(hwnd as *mut c_void)),
                WM_SYSCOMMAND,
                WPARAM(SC_RESTORE as usize),
                LPARAM(0),
            )
        }
        .map_err(|e| ShellWin32Error::win32("PostMessageW(WM_SYSCOMMAND, SC_RESTORE)", e))
    }

    fn show_window_async_restore(&mut self, hwnd: isize) -> Result<()> {
        let ok = unsafe { ShowWindowAsync(HWND(hwnd as *mut c_void), SW_RESTORE) }.as_bool();
        if ok {
            Ok(())
        } else {
            Err(ShellWin32Error::InvalidState(format!(
                "ShowWindowAsync(SW_RESTORE) returned FALSE for HWND {hwnd:#x}"
            )))
        }
    }

    fn activate_non_minimized_window(&mut self, hwnd: isize) -> Result<()> {
        activate_non_minimized_hwnd(HWND(hwnd as *mut c_void));
        Ok(())
    }
}

/// Executes the standard single-command atomic restore sequence through `ops`:
/// 1. Verify `is_iconic(hwnd) == true` (if non-minimized, only activate — never send restore).
/// 2. Call `allow_set_foreground_window(owner_pid)` to grant foreground activation permission.
/// 3. If `!is_hung_app_window(hwnd)`, send **a single** `PostMessageW(WM_SYSCOMMAND, SC_RESTORE)`
///    and return immediately on success (zero `ShowWindow`/`ShowWindowAsync` calls).
/// 4. Strictly if `is_hung_app_window(hwnd)` is true OR `PostMessageW` returns an error, fall back
///    to a single `ShowWindowAsync(SW_RESTORE)` (never firing both commands on a responsive window).
pub fn restore_minimized_window_atomic_with<O: AtomicRestoreOps + ?Sized>(
    ops: &mut O,
    hwnd: isize,
) -> Result<AtomicRestoreOutcome> {
    if hwnd == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    if !ops.is_window(hwnd) {
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {hwnd:#x} is not a valid window"
        )));
    }
    if !ops.is_iconic(hwnd) {
        ops.activate_non_minimized_window(hwnd)?;
        return Ok(AtomicRestoreOutcome::AlreadyRestoredFocused);
    }

    let owner_pid = ops.window_owner_pid(hwnd);
    let _ = ops.allow_set_foreground_window(owner_pid);

    if ops.is_hung_app_window(hwnd) {
        ops.show_window_async_restore(hwnd)?;
        return Ok(AtomicRestoreOutcome::FallbackShowWindowAsync {
            reason: RestoreFallbackReason::HungWindow,
        });
    }

    match ops.post_syscommand_restore(hwnd) {
        Ok(()) => Ok(AtomicRestoreOutcome::SysCommandRestore),
        Err(_) => {
            ops.show_window_async_restore(hwnd)?;
            Ok(AtomicRestoreOutcome::FallbackShowWindowAsync {
                reason: RestoreFallbackReason::PostMessageFailed,
            })
        }
    }
}

/// Production single-command atomic restore for a live Win32 `HWND`.
///
/// Replaces the legacy `ShowWindow(SW_RESTORE) + PostMessageW(SC_RESTORE)` double-fire race so
/// maximized (`WPF_RESTORETOMAXIMIZED`) and normal windows restore in one clean transition.
pub fn restore_minimized_window_atomic(hwnd: isize) -> Result<AtomicRestoreOutcome> {
    restore_minimized_window_atomic_with(&mut Win32AtomicRestoreOps, hwnd)
}

/// Orders visible windows of a foreground app for flicker-free minimization: all non-foreground
/// secondary windows first (deepest-to-shallowest relative to front-to-back input Z-order),
/// followed strictly LAST by `primary_hwnd`, preventing focus bounce across sibling windows.
pub fn order_minimize_hwnds_secondary_first(primary_hwnd: isize, hwnds: &[isize]) -> Vec<isize> {
    let mut secondaries = Vec::with_capacity(hwnds.len());
    for &h in hwnds {
        if h == 0 || h == primary_hwnd || secondaries.contains(&h) {
            continue;
        }
        secondaries.push(h);
    }
    secondaries.reverse();
    if primary_hwnd != 0 {
        secondaries.push(primary_hwnd);
    }
    secondaries
}

/// Minimizes a foreground app's visible windows in secondary-first, primary-last order via
/// [`crate::controls::minimize_window`] (`PostMessageW(WM_SYSCOMMAND, SC_MINIMIZE)`), returning
/// how many windows accepted a minimize command.
pub fn minimize_foreground_app_windows(primary_hwnd: isize, all_hwnds: &[isize]) -> Result<usize> {
    let ordered = order_minimize_hwnds_secondary_first(primary_hwnd, all_hwnds);
    let mut minimized = 0usize;
    for raw in ordered {
        if crate::controls::minimize_window(raw).is_ok() {
            minimized += 1;
        }
    }
    Ok(minimized)
}

/// Abstraction over Win32 window management side effects for pure-mockable Dock click execution.
pub trait WindowActionOps {
    fn launch_app(&mut self, path: &Path) -> Result<()>;
    fn reveal_in_explorer(&mut self, path: &Path) -> Result<()>;
    fn unhide_windows(&mut self, hwnds: &[isize]) -> Result<()>;
    fn hide_app_windows(&mut self, app_id: &str, hwnds: &[isize]) -> Result<()>;
    fn minimize_app_windows(&mut self, hwnds: &[isize]) -> Result<()>;
    fn bring_to_front_preserving_z_order(&mut self, hwnds_back_to_front: &[isize]) -> Result<()>;
    fn focus_window(&mut self, hwnd: isize) -> Result<()>;
    fn restore_minimized_window(&mut self, hwnd: isize) -> Result<()>;
    fn switch_to_previous_app(
        &mut self,
        unhide_hwnds: &[isize],
        z_order_back_to_front: &[isize],
        focus_hwnd: Option<isize>,
    ) -> Result<()>;

    /// Optional single-step hook: returns whether `hwnd` is currently minimized (`IsIconic`).
    fn is_window_iconic(&self, _hwnd: isize) -> bool {
        true
    }

    /// Optional single-step hook: returns the owning process ID (`GetWindowThreadProcessId`).
    fn window_owner_pid(&self, _hwnd: isize) -> u32 {
        0
    }

    /// Optional single-step hook: returns whether `hwnd` is hung (`IsHungAppWindow`).
    fn is_hung_app_window(&self, _hwnd: isize) -> bool {
        false
    }

    /// Optional single-step hook: grants foreground permission (`AllowSetForegroundWindow`).
    fn allow_set_foreground_window(&mut self, _owner_pid: u32) -> bool {
        true
    }

    /// Optional single-step hook: posts single `WM_SYSCOMMAND(SC_RESTORE)` to `hwnd`.
    fn post_syscommand_restore(&mut self, _hwnd: isize) -> Result<()> {
        Ok(())
    }

    /// Optional single-step hook: fallback single `ShowWindowAsync(SW_RESTORE)` to `hwnd`.
    fn show_window_async_restore(&mut self, _hwnd: isize) -> Result<()> {
        Ok(())
    }
}

/// Executes the standard single-command atomic restore sequence against any [`WindowActionOps`]
/// implementation's single-step hooks (useful for testing `WindowActionOps` mocks end-to-end).
pub fn execute_atomic_restore_via_window_ops<O: WindowActionOps + ?Sized>(
    ops: &mut O,
    hwnd: isize,
) -> Result<AtomicRestoreOutcome> {
    if hwnd == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    if !ops.is_window_iconic(hwnd) {
        ops.focus_window(hwnd)?;
        return Ok(AtomicRestoreOutcome::AlreadyRestoredFocused);
    }
    let owner_pid = ops.window_owner_pid(hwnd);
    let _ = ops.allow_set_foreground_window(owner_pid);
    if ops.is_hung_app_window(hwnd) {
        ops.show_window_async_restore(hwnd)?;
        return Ok(AtomicRestoreOutcome::FallbackShowWindowAsync {
            reason: RestoreFallbackReason::HungWindow,
        });
    }
    match ops.post_syscommand_restore(hwnd) {
        Ok(()) => Ok(AtomicRestoreOutcome::SysCommandRestore),
        Err(_) => {
            ops.show_window_async_restore(hwnd)?;
            Ok(AtomicRestoreOutcome::FallbackShowWindowAsync {
                reason: RestoreFallbackReason::PostMessageFailed,
            })
        }
    }
}

fn pick_most_recently_active_hwnd(windows: &[DockWindowInfo]) -> Option<isize> {
    let mut best: Option<&DockWindowInfo> = None;
    for w in windows {
        if w.hwnd == 0 || w.is_minimized {
            continue;
        }
        match best {
            None => best = Some(w),
            Some(cur) if w.last_active_seq > cur.last_active_seq => best = Some(w),
            _ => {}
        }
    }
    best.map(|w| w.hwnd)
}

fn pick_most_recently_minimized_hwnd(windows: &[DockWindowInfo]) -> Option<isize> {
    let mut best: Option<&DockWindowInfo> = None;
    for w in windows {
        if w.hwnd == 0 || !w.is_minimized {
            continue;
        }
        match best {
            None => best = Some(w),
            Some(cur) if w.last_minimized_seq > cur.last_minimized_seq => best = Some(w),
            _ => {}
        }
    }
    best.map(|w| w.hwnd)
}

fn compute_unhide_and_z_order(windows: &[DockWindowInfo]) -> (Vec<isize>, Vec<isize>, Option<isize>) {
    let mut unhide_hwnds = Vec::new();
    let mut front_to_back = Vec::new();
    for w in windows {
        if w.hwnd == 0 || w.is_minimized {
            continue;
        }
        if w.is_hidden {
            unhide_hwnds.push(w.hwnd);
        }
        front_to_back.push(w.hwnd);
    }
    let focus_hwnd = pick_most_recently_active_hwnd(windows);
    front_to_back.reverse();
    (unhide_hwnds, front_to_back, focus_hwnd)
}

fn decide_normal_activation(
    input: &DockClickInput,
    toggle_minimize_if_foreground: bool,
) -> DockClickAction {
    if !input.is_running {
        return DockClickAction::LaunchApp {
            path: input.effective_launch_path().map(Path::to_path_buf),
            should_bounce: input.launch_anim_enabled && !input.is_foreground_app,
        };
    }

    if input.windows.is_empty() {
        return DockClickAction::ReopenEmptyRunningApp {
            path: input.effective_launch_path().map(Path::to_path_buf),
            should_bounce: input.launch_anim_enabled && !input.is_foreground_app,
        };
    }

    let unminimized: Vec<&DockWindowInfo> = input
        .windows
        .iter()
        .filter(|w| w.hwnd != 0 && !w.is_minimized)
        .collect();

    if !unminimized.is_empty() {
        let has_visible_unminimized = unminimized.iter().any(|w| !w.is_hidden);
        if input.is_foreground_app && has_visible_unminimized {
            let front_hwnd = pick_most_recently_active_hwnd(&input.windows);
            if toggle_minimize_if_foreground {
                let visible_hwnds: Vec<isize> = unminimized
                    .iter()
                    .filter(|w| !w.is_hidden)
                    .map(|w| w.hwnd)
                    .collect();
                let primary_hwnd = front_hwnd
                    .or_else(|| visible_hwnds.first().copied())
                    .unwrap_or(0);
                let ordered_hwnds =
                    order_minimize_hwnds_secondary_first(primary_hwnd, &visible_hwnds);
                return DockClickAction::MinimizeForegroundApp {
                    primary_hwnd,
                    all_hwnds: ordered_hwnds,
                };
            }
            return DockClickAction::ReopenForegroundNoOp { front_hwnd };
        }
        let (unhide_hwnds, z_order_back_to_front, focus_hwnd) =
            compute_unhide_and_z_order(&input.windows);
        if let Some(focus) = focus_hwnd {
            return DockClickAction::ActivateAppPreservingZOrder {
                unhide_hwnds,
                z_order_back_to_front,
                focus_hwnd: focus,
            };
        }
    }

    if let Some(hwnd) = pick_most_recently_minimized_hwnd(&input.windows) {
        return DockClickAction::RestoreMostRecentlyMinimized { hwnd };
    }

    DockClickAction::ReopenEmptyRunningApp {
        path: input.effective_launch_path().map(Path::to_path_buf),
        should_bounce: input.launch_anim_enabled && !input.is_foreground_app,
    }
}

/// Pure, side-effect-free Dock click & modifier decision state machine.
///
/// Precedence order:
/// 1. `(Ctrl || Win) && Alt + Click` -> [`DockClickAction::SingleAppFocus`]
/// 2. `(Ctrl || Win) + Click` -> [`DockClickAction::RevealInExplorer`]
/// 3. `Alt + Click` on foreground app -> [`DockClickAction::HideForegroundAndSwitchPrevious`]
/// 4. `Alt + Click` on background app -> activate without toggle-minimize; plain left-click ->
///    toggle-minimize if foreground, else activate/restore/launch.
pub fn decide_dock_click(input: &DockClickInput) -> DockClickAction {
    let primary_cmd = input.modifiers.ctrl || input.modifiers.win;

    // 1. Ctrl/Win + Alt + Click -> SingleAppFocus (activate/restore/launch target & hide others).
    if primary_cmd && input.modifiers.alt {
        let target_action = decide_normal_activation(input, false);
        let target_key = normalize_app_key(&input.app_id);
        let mut hide_others = Vec::new();
        for other in &input.other_apps_windows {
            if !target_key.is_empty() && normalize_app_key(&other.app_id) == target_key {
                continue;
            }
            let visible_hwnds: Vec<isize> = other
                .windows
                .iter()
                .filter(|w| w.hwnd != 0 && !w.is_minimized && !w.is_hidden)
                .map(|w| w.hwnd)
                .collect();
            if !visible_hwnds.is_empty() {
                hide_others.push((other.app_id.clone(), visible_hwnds));
            }
        }
        return DockClickAction::SingleAppFocus {
            target_action: Box::new(target_action),
            hide_others,
        };
    }

    // 2. Ctrl/Win + Click -> Reveal in Explorer.
    if primary_cmd {
        return DockClickAction::RevealInExplorer {
            path: input.effective_reveal_path().map(Path::to_path_buf),
        };
    }

    // 3. Alt + Click on currently foreground app -> Hide foreground & switch to previous app.
    if input.modifiers.alt && input.is_foreground_app {
        let hide_hwnds: Vec<isize> = input
            .windows
            .iter()
            .filter(|w| w.hwnd != 0 && !w.is_minimized && !w.is_hidden)
            .map(|w| w.hwnd)
            .collect();
        let (previous_unhide_hwnds, previous_z_order_back_to_front, previous_focus_hwnd) =
            compute_unhide_and_z_order(&input.previous_app_windows);
        return DockClickAction::HideForegroundAndSwitchPrevious {
            app_id: input.app_id.clone(),
            hide_hwnds,
            previous_unhide_hwnds,
            previous_z_order_back_to_front,
            previous_focus_hwnd,
        };
    }

    // 4. Plain left-click toggles minimize when foreground; Alt+Click on background app activates.
    decide_normal_activation(input, !input.modifiers.alt)
}

fn execute_leaf_action<O: WindowActionOps + ?Sized>(
    ops: &mut O,
    action: &DockClickAction,
    outcome: &mut DockClickOutcome,
) -> Result<()> {
    match action {
        DockClickAction::LaunchApp {
            path,
            should_bounce,
        }
        | DockClickAction::ReopenEmptyRunningApp {
            path,
            should_bounce,
        } => {
            outcome.should_bounce = *should_bounce;
            if let Some(target) = path {
                ops.launch_app(target)?;
                outcome.launched_path = Some(target.clone());
            } else {
                return Err(ShellWin32Error::NotFound(
                    "no launch_path or exe_path available to launch".into(),
                ));
            }
        }
        DockClickAction::ActivateAppPreservingZOrder {
            unhide_hwnds,
            z_order_back_to_front,
            focus_hwnd,
        } => {
            if !unhide_hwnds.is_empty() {
                ops.unhide_windows(unhide_hwnds)?;
                outcome.unhidden_hwnds.extend_from_slice(unhide_hwnds);
            }
            if !z_order_back_to_front.is_empty() {
                ops.bring_to_front_preserving_z_order(z_order_back_to_front)?;
                outcome.z_ordered_hwnds.extend_from_slice(z_order_back_to_front);
            }
            ops.focus_window(*focus_hwnd)?;
            outcome.focused_hwnd = Some(*focus_hwnd);
        }
        DockClickAction::MinimizeForegroundApp {
            primary_hwnd,
            all_hwnds,
        } => {
            if *primary_hwnd != 0
                && all_hwnds.len() > 1
                && all_hwnds.last().copied() != Some(*primary_hwnd)
            {
                let mut reordered: Vec<isize> = all_hwnds
                    .iter()
                    .copied()
                    .filter(|&h| h != 0 && h != *primary_hwnd)
                    .collect();
                reordered.push(*primary_hwnd);
                ops.minimize_app_windows(&reordered)?;
                outcome.minimized_calls += reordered.len();
            } else {
                ops.minimize_app_windows(all_hwnds)?;
                outcome.minimized_calls += all_hwnds.len();
            }
            outcome.focused_hwnd = Some(*primary_hwnd);
        }
        DockClickAction::ReopenForegroundNoOp { front_hwnd } => {
            outcome.focused_hwnd = *front_hwnd;
        }
        DockClickAction::RestoreMostRecentlyMinimized { hwnd } => {
            ops.restore_minimized_window(*hwnd)?;
            outcome.restored_hwnds.push(*hwnd);
            outcome.focused_hwnd = Some(*hwnd);
        }
        DockClickAction::RevealInExplorer { path } => {
            if let Some(target) = path {
                ops.reveal_in_explorer(target)?;
                outcome.revealed_path = Some(target.clone());
            } else {
                return Err(ShellWin32Error::NotFound(
                    "no exe_path or launch_path available to reveal".into(),
                ));
            }
        }
        DockClickAction::HideForegroundAndSwitchPrevious {
            app_id,
            hide_hwnds,
            previous_unhide_hwnds,
            previous_z_order_back_to_front,
            previous_focus_hwnd,
        } => {
            if !hide_hwnds.is_empty() {
                ops.hide_app_windows(app_id, hide_hwnds)?;
                outcome.hidden_hwnds.extend_from_slice(hide_hwnds);
            }
            if !previous_unhide_hwnds.is_empty()
                || !previous_z_order_back_to_front.is_empty()
                || previous_focus_hwnd.is_some()
            {
                ops.switch_to_previous_app(
                    previous_unhide_hwnds,
                    previous_z_order_back_to_front,
                    *previous_focus_hwnd,
                )?;
                outcome.unhidden_hwnds.extend_from_slice(previous_unhide_hwnds);
                outcome
                    .z_ordered_hwnds
                    .extend_from_slice(previous_z_order_back_to_front);
                outcome.focused_hwnd = *previous_focus_hwnd;
            }
        }
        DockClickAction::SingleAppFocus {
            target_action,
            hide_others,
        } => {
            execute_leaf_action(ops, target_action, outcome)?;
            for (other_app_id, hwnds) in hide_others {
                if !hwnds.is_empty() {
                    ops.hide_app_windows(other_app_id, hwnds)?;
                    outcome.hidden_hwnds.extend_from_slice(hwnds);
                }
            }
        }
    }
    Ok(())
}

/// Evaluates [`decide_dock_click`] and executes the resulting action through `ops`.
pub fn execute_dock_click<O: WindowActionOps + ?Sized>(
    ops: &mut O,
    input: &DockClickInput,
) -> Result<DockClickOutcome> {
    let action = decide_dock_click(input);
    let mut outcome = DockClickOutcome {
        action: action.clone(),
        should_bounce: false,
        minimized_calls: 0,
        cycled_calls: 0,
        restored_hwnds: Vec::new(),
        hidden_hwnds: Vec::new(),
        unhidden_hwnds: Vec::new(),
        z_ordered_hwnds: Vec::new(),
        focused_hwnd: None,
        launched_path: None,
        revealed_path: None,
    };
    execute_leaf_action(ops, &action, &mut outcome)?;
    Ok(outcome)
}

// ---------------------------------------------------------------------------
// Production Win32 `WindowActionOps` Implementation
// ---------------------------------------------------------------------------

/// Live Win32 implementation of [`WindowActionOps`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32WindowActionOps;

impl WindowActionOps for Win32WindowActionOps {
    fn launch_app(&mut self, path: &Path) -> Result<()> {
        launch_path_shell_execute(path, None)
    }

    fn reveal_in_explorer(&mut self, path: &Path) -> Result<()> {
        win32_reveal_in_explorer(path)
    }

    fn unhide_windows(&mut self, hwnds: &[isize]) -> Result<()> {
        for &raw in hwnds {
            if raw == 0 {
                continue;
            }
            let hwnd = HWND(raw as *mut c_void);
            if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                if unsafe { IsIconic(hwnd) }.as_bool() {
                    let _ = restore_minimized_window_atomic(raw);
                } else {
                    unsafe {
                        let _ = ShowWindowAsync(hwnd, SW_SHOW);
                    }
                }
            }
        }
        clear_app_hidden_hwnds(hwnds);
        Ok(())
    }

    fn hide_app_windows(&mut self, app_id: &str, hwnds: &[isize]) -> Result<()> {
        let mut live_hwnds = Vec::with_capacity(hwnds.len());
        for &raw in hwnds {
            if raw == 0 || live_hwnds.contains(&raw) {
                continue;
            }
            let hwnd = HWND(raw as *mut c_void);
            if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                live_hwnds.push(raw);
            }
        }
        if live_hwnds.is_empty() {
            return Err(ShellWin32Error::NotFound(format!(
                "no live windows to hide for '{app_id}'"
            )));
        }

        // Register BEFORE hiding so all 4 fail-safe restoration paths cover these HWNDs atomically.
        record_app_hidden_hwnds(app_id, &live_hwnds);

        let mut already_hidden = Vec::new();
        let mut attempted = Vec::new();
        let mut last_err: Option<ShellWin32Error> = None;

        for &raw in &live_hwnds {
            let hwnd = HWND(raw as *mut c_void);
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                already_hidden.push(raw);
                continue;
            }
            let async_ok = unsafe { ShowWindowAsync(hwnd, SW_HIDE) }.as_bool();
            if !async_ok
                && let Err(err) = unsafe {
                    SetWindowPos(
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
                    )
                }
            {
                last_err = Some(ShellWin32Error::win32("SetWindowPos(SWP_HIDEWINDOW)", err));
            }
            attempted.push(raw);
        }

        // Wait briefly (<= 90ms) for target UI threads to process SW_HIDE.
        if !attempted.is_empty() {
            for _ in 0..6 {
                let any_still_visible = attempted.iter().any(|&raw| {
                    let h = HWND(raw as *mut c_void);
                    unsafe { IsWindow(Some(h)) }.as_bool() && unsafe { IsWindowVisible(h) }.as_bool()
                });
                if !any_still_visible {
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
        }

        let mut hidden_or_minimized = already_hidden.len();
        let mut minimize_fallback = Vec::new();

        for &raw in &attempted {
            let hwnd = HWND(raw as *mut c_void);
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                clear_app_hidden_hwnds(&[raw]);
                hidden_or_minimized += 1;
            } else if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                hidden_or_minimized += 1;
            } else {
                // Window refused SW_HIDE (e.g. UWP ApplicationFrameWindow, custom chrome, or UIPI).
                // Never leave a still-visible window registered as hidden; fall back to minimizing
                // via `WM_SYSCOMMAND(SC_MINIMIZE)` (permitted across integrity levels).
                clear_app_hidden_hwnds(&[raw]);
                if let Err(err) = crate::controls::minimize_window(raw) {
                    last_err = Some(err);
                }
                minimize_fallback.push(raw);
            }
        }

        if !minimize_fallback.is_empty() {
            for _ in 0..6 {
                let all_settled = minimize_fallback.iter().all(|&raw| {
                    let h = HWND(raw as *mut c_void);
                    !unsafe { IsWindow(Some(h)) }.as_bool()
                        || !unsafe { IsWindowVisible(h) }.as_bool()
                        || unsafe { IsIconic(h) }.as_bool()
                });
                if all_settled {
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
            for &raw in &minimize_fallback {
                let h = HWND(raw as *mut c_void);
                if !unsafe { IsWindow(Some(h)) }.as_bool()
                    || !unsafe { IsWindowVisible(h) }.as_bool()
                    || unsafe { IsIconic(h) }.as_bool()
                {
                    hidden_or_minimized += 1;
                }
            }
        }

        if hidden_or_minimized > 0 {
            Ok(())
        } else {
            Err(last_err.unwrap_or_else(|| {
                ShellWin32Error::InvalidState(format!(
                    "windows refused SW_HIDE/SW_MINIMIZE for '{app_id}' (possibly elevated UIPI process)"
                ))
            }))
        }
    }

    fn minimize_app_windows(&mut self, hwnds: &[isize]) -> Result<()> {
        for &raw in hwnds {
            if raw == 0 {
                continue;
            }
            let _ = crate::controls::minimize_window(raw);
        }
        Ok(())
    }

    fn bring_to_front_preserving_z_order(&mut self, hwnds_back_to_front: &[isize]) -> Result<()> {
        for &raw in hwnds_back_to_front {
            if raw == 0 {
                continue;
            }
            let hwnd = HWND(raw as *mut c_void);
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                continue;
            }
            // Never restore or touch minimized (IsIconic) windows when raising unminimized siblings.
            if unsafe { IsIconic(hwnd) }.as_bool() {
                continue;
            }
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOP),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        Ok(())
    }

    fn focus_window(&mut self, hwnd: isize) -> Result<()> {
        if hwnd == 0 {
            return Err(ShellWin32Error::InvalidState("null HWND".into()));
        }
        let h = HWND(hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(h)) }.as_bool() {
            return Err(ShellWin32Error::NotFound(format!(
                "HWND {hwnd:#x} is not a valid window"
            )));
        }
        focus_window_hwnd(h);
        Ok(())
    }

    fn restore_minimized_window(&mut self, hwnd: isize) -> Result<()> {
        restore_minimized_window_atomic(hwnd).map(|_| ())
    }

    fn is_window_iconic(&self, hwnd: isize) -> bool {
        Win32AtomicRestoreOps.is_iconic(hwnd)
    }

    fn window_owner_pid(&self, hwnd: isize) -> u32 {
        Win32AtomicRestoreOps.window_owner_pid(hwnd)
    }

    fn is_hung_app_window(&self, hwnd: isize) -> bool {
        Win32AtomicRestoreOps.is_hung_app_window(hwnd)
    }

    fn allow_set_foreground_window(&mut self, owner_pid: u32) -> bool {
        Win32AtomicRestoreOps.allow_set_foreground_window(owner_pid)
    }

    fn post_syscommand_restore(&mut self, hwnd: isize) -> Result<()> {
        Win32AtomicRestoreOps.post_syscommand_restore(hwnd)
    }

    fn show_window_async_restore(&mut self, hwnd: isize) -> Result<()> {
        Win32AtomicRestoreOps.show_window_async_restore(hwnd)
    }

    fn switch_to_previous_app(
        &mut self,
        unhide_hwnds: &[isize],
        z_order_back_to_front: &[isize],
        focus_hwnd: Option<isize>,
    ) -> Result<()> {
        if !unhide_hwnds.is_empty() {
            self.unhide_windows(unhide_hwnds)?;
        }
        if !z_order_back_to_front.is_empty() {
            self.bring_to_front_preserving_z_order(z_order_back_to_front)?;
        }
        if let Some(focus) = focus_hwnd {
            self.focus_window(focus)?;
        }
        Ok(())
    }
}

/// Queries live top-level windows belonging to an app in front-to-back Z-order as
/// [`DockWindowInfo`] entries, annotating any app-hidden windows stored in the hidden tracker.
pub fn collect_dock_windows_for_app(
    app_id: &str,
    live_hwnds_front_to_back: &[isize],
    active_seq_map: &HashMap<isize, u64>,
    minimized_seq_map: &HashMap<isize, u64>,
) -> Vec<DockWindowInfo> {
    let hidden_set = hidden_app_hwnds(app_id);
    let mut out = Vec::with_capacity(live_hwnds_front_to_back.len() + hidden_set.len());
    for &raw in live_hwnds_front_to_back {
        if raw == 0 {
            continue;
        }
        let h = HWND(raw as *mut c_void);
        if !unsafe { IsWindow(Some(h)) }.as_bool() {
            continue;
        }
        let is_minimized = unsafe { IsIconic(h) }.as_bool();
        let is_hidden = hidden_set.contains(&raw);
        out.push(DockWindowInfo {
            hwnd: raw,
            is_minimized,
            is_hidden,
            last_active_seq: active_seq_map.get(&raw).copied().unwrap_or(0),
            last_minimized_seq: minimized_seq_map.get(&raw).copied().unwrap_or(0),
        });
    }
    for raw in hidden_set {
        if raw != 0 && !out.iter().any(|w| w.hwnd == raw) {
            let h = HWND(raw as *mut c_void);
            if unsafe { IsWindow(Some(h)) }.as_bool() {
                out.push(DockWindowInfo {
                    hwnd: raw,
                    is_minimized: unsafe { IsIconic(h) }.as_bool(),
                    is_hidden: true,
                    last_active_seq: active_seq_map.get(&raw).copied().unwrap_or(0),
                    last_minimized_seq: minimized_seq_map.get(&raw).copied().unwrap_or(0),
                });
            }
        }
    }
    out
}

/// Helper verifying whether `rect` overlaps `other` (used to validate no accidental work-area
/// assumptions in dock-click contexts).
#[inline]
pub const fn dock_rect_non_empty(rect: RECT) -> bool {
    rect.right > rect.left && rect.bottom > rect.top
}

// ---------------------------------------------------------------------------
// File Drop Launching (`open_files_with_app`)
// ---------------------------------------------------------------------------

/// Formats dropped file paths into safely quoted Windows command-line arguments.
pub fn format_launch_file_arguments(files: &[PathBuf]) -> String {
    let mut parts = Vec::with_capacity(files.len());
    for f in files {
        let s = f.to_string_lossy();
        let escaped = s.replace('"', "\\\"");
        parts.push(format!("\"{escaped}\""));
    }
    parts.join(" ")
}

fn launch_path_shell_execute(path: &Path, params: Option<&str>) -> Result<()> {
    let _com = ComGuard::init_sta();
    let wide_file = HSTRING::from(path.as_os_str());
    let wide_params = params.map(HSTRING::from);
    let wide_dir = path
        .is_absolute()
        .then(|| path.parent())
        .flatten()
        .filter(|dir| dir.is_dir())
        .map(|dir| HSTRING::from(dir.as_os_str()));

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_DEFAULT,
        lpVerb: PCWSTR::null(),
        lpFile: PCWSTR(wide_file.as_ptr()),
        lpParameters: wide_params
            .as_ref()
            .map(|p| PCWSTR(p.as_ptr()))
            .unwrap_or(PCWSTR::null()),
        lpDirectory: wide_dir
            .as_ref()
            .map(|d| PCWSTR(d.as_ptr()))
            .unwrap_or(PCWSTR::null()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut sei) }.is_ok() {
        return Ok(());
    }

    sei.lpVerb = w!("open");
    unsafe { ShellExecuteExW(&mut sei) }
        .map_err(|e| ShellWin32Error::win32("ShellExecuteExW", e))
}

/// Restores `hwnd` if minimized and focuses it; if `hwnd` remains `IsIconic` due to Windows UIPI
/// (e.g., an elevated `High`-integrity app such as `Argus-admin` clicked from a `Medium`-integrity
/// shell), falls back to launching `fallback_launch_path` so the elevated single-instance process
/// activates its own window. Returns `Ok(true)` when the launch fallback was invoked.
pub fn restore_or_reopen_hwnd(
    hwnd: isize,
    fallback_launch_path: Option<&Path>,
) -> Result<bool> {
    if hwnd == 0 {
        if let Some(target) = fallback_launch_path {
            launch_path_shell_execute(target, None)?;
            return Ok(true);
        }
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    let h = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool() {
        if let Some(target) = fallback_launch_path {
            launch_path_shell_execute(target, None)?;
            return Ok(true);
        }
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {hwnd:#x} is not a valid window"
        )));
    }

    let outcome = restore_minimized_window_atomic(hwnd)?;

    if outcome != AtomicRestoreOutcome::AlreadyRestoredFocused {
        if !unsafe { IsIconic(h) }.as_bool() {
            activate_non_minimized_hwnd(h);
            return Ok(false);
        }
        // Elevated apps (e.g. `argus-admin.exe`) process `WM_SYSCOMMAND(SC_RESTORE)` asynchronously.
        // Wait up to 240ms (early-exiting immediately once `!IsIconic`) before assuming UIPI blocked
        // restore and falling back to relaunching the target executable. Never re-send `SW_RESTORE`
        // or `SC_RESTORE` once the single atomic restore command has been posted.
        for _ in 0..16 {
            thread::sleep(Duration::from_millis(15));
            if !unsafe { IsIconic(h) }.as_bool() {
                activate_non_minimized_hwnd(h);
                return Ok(false);
            }
        }
        if unsafe { IsIconic(h) }.as_bool()
            && let Some(target) = fallback_launch_path
        {
            launch_path_shell_execute(target, None)?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// Opens dropped `files` with `exe_or_shortcut` cleanly via `ShellExecuteExW` (never `SendMessageW`).
///
/// If `files` is empty, launches `exe_or_shortcut` directly.
pub fn open_files_with_app(exe_or_shortcut: &Path, files: &[PathBuf]) -> Result<()> {
    if exe_or_shortcut.as_os_str().is_empty() {
        return Err(ShellWin32Error::InvalidState(
            "exe_or_shortcut path cannot be empty".into(),
        ));
    }
    if files.is_empty() {
        return launch_path_shell_execute(exe_or_shortcut, None);
    }
    let args = format_launch_file_arguments(files);
    launch_path_shell_execute(exe_or_shortcut, Some(&args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockOps {
        calls: Vec<String>,
        launched: Vec<PathBuf>,
        revealed: Vec<PathBuf>,
        unhidden: Vec<isize>,
        hidden: Vec<(String, Vec<isize>)>,
        z_ordered: Vec<Vec<isize>>,
        focused: Vec<isize>,
        restored: Vec<isize>,
    }

    impl WindowActionOps for MockOps {
        fn launch_app(&mut self, path: &Path) -> Result<()> {
            self.calls.push(format!("launch:{}", path.display()));
            self.launched.push(path.to_path_buf());
            Ok(())
        }

        fn reveal_in_explorer(&mut self, path: &Path) -> Result<()> {
            self.calls.push(format!("reveal:{}", path.display()));
            self.revealed.push(path.to_path_buf());
            Ok(())
        }

        fn unhide_windows(&mut self, hwnds: &[isize]) -> Result<()> {
            self.calls.push(format!("unhide:{hwnds:?}"));
            self.unhidden.extend_from_slice(hwnds);
            Ok(())
        }

        fn hide_app_windows(&mut self, app_id: &str, hwnds: &[isize]) -> Result<()> {
            self.calls.push(format!("hide:{app_id}:{hwnds:?}"));
            self.hidden.push((app_id.to_string(), hwnds.to_vec()));
            Ok(())
        }

        fn minimize_app_windows(&mut self, hwnds: &[isize]) -> Result<()> {
            self.calls.push(format!("minimize:{hwnds:?}"));
            Ok(())
        }

        fn bring_to_front_preserving_z_order(&mut self, hwnds_back_to_front: &[isize]) -> Result<()> {
            self.calls.push(format!("zorder:{hwnds_back_to_front:?}"));
            self.z_ordered.push(hwnds_back_to_front.to_vec());
            Ok(())
        }

        fn focus_window(&mut self, hwnd: isize) -> Result<()> {
            self.calls.push(format!("focus:{hwnd}"));
            self.focused.push(hwnd);
            Ok(())
        }

        fn restore_minimized_window(&mut self, hwnd: isize) -> Result<()> {
            self.calls.push(format!("restore:{hwnd}"));
            self.restored.push(hwnd);
            Ok(())
        }

        fn switch_to_previous_app(
            &mut self,
            unhide_hwnds: &[isize],
            z_order_back_to_front: &[isize],
            focus_hwnd: Option<isize>,
        ) -> Result<()> {
            self.calls.push(format!(
                "switch_prev:{unhide_hwnds:?}:{z_order_back_to_front:?}:{focus_hwnd:?}"
            ));
            self.unhidden.extend_from_slice(unhide_hwnds);
            if !z_order_back_to_front.is_empty() {
                self.z_ordered.push(z_order_back_to_front.to_vec());
            }
            if let Some(h) = focus_hwnd {
                self.focused.push(h);
            }
            Ok(())
        }
    }

    #[test]
    fn normal_click_four_branches_match_macos_spec() {
        // Branch A: not running -> launch + bounce.
        let mut ops = MockOps::default();
        let out_a = execute_dock_click(
            &mut ops,
            &DockClickInput {
                app_id: "notepad".into(),
                exe_path: Some(PathBuf::from(r"C:\Windows\notepad.exe")),
                is_running: false,
                is_foreground_app: false,
                launch_anim_enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(out_a.should_bounce);
        assert_eq!(ops.launched.len(), 1);
        assert_eq!(out_a.minimized_calls, 0);

        // Branch B (background): 2 unminimized (front=102, back=101) + 1 minimized (103).
        // Must raise back-to-front [101, 102], focus 102 (or highest last_active_seq), NEVER touch 103!
        let mut ops = MockOps::default();
        let out_b_bg = execute_dock_click(
            &mut ops,
            &DockClickInput {
                app_id: "chrome".into(),
                is_running: true,
                is_foreground_app: false,
                windows: vec![
                    DockWindowInfo {
                        hwnd: 102,
                        is_minimized: false,
                        is_hidden: false,
                        last_active_seq: 50,
                        last_minimized_seq: 0,
                    },
                    DockWindowInfo {
                        hwnd: 101,
                        is_minimized: false,
                        is_hidden: false,
                        last_active_seq: 30,
                        last_minimized_seq: 0,
                    },
                    DockWindowInfo {
                        hwnd: 103,
                        is_minimized: true,
                        is_hidden: false,
                        last_active_seq: 10,
                        last_minimized_seq: 40,
                    },
                ],
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!out_b_bg.should_bounce);
        assert_eq!(ops.z_ordered, vec![vec![101, 102]]);
        assert_eq!(ops.focused, vec![102]);
        assert!(ops.restored.is_empty(), "minimized window 103 must NOT be touched");

        // Branch B (foreground plain click): toggle-minimizes visible windows into the Dock,
        // ordering non-foreground secondary windows first and foreground primary window strictly LAST!
        let mut ops = MockOps::default();
        let out_b_fg = execute_dock_click(
            &mut ops,
            &DockClickInput {
                app_id: "chrome".into(),
                is_running: true,
                is_foreground_app: true,
                windows: vec![
                    DockWindowInfo::new(102),
                    DockWindowInfo::new(101),
                    DockWindowInfo::new(100),
                ],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            out_b_fg.action,
            DockClickAction::MinimizeForegroundApp {
                primary_hwnd: 102,
                all_hwnds: vec![100, 101, 102],
            }
        );
        assert_eq!(out_b_fg.minimized_calls, 3);
        assert_eq!(out_b_fg.cycled_calls, 0);
        assert_eq!(ops.calls, vec!["minimize:[100, 101, 102]"]);

        // Deleted `.lnk` launch_path falls back cleanly to an existing `exe_path`.
        let fallback_input = DockClickInput {
            app_id: "notepad".into(),
            launch_path: Some(PathBuf::from(
                r"C:\NonExistent_Rune_Test_Dir_99999\missing_shortcut.lnk",
            )),
            exe_path: Some(PathBuf::from(r"C:\Windows\System32\notepad.exe")),
            is_running: false,
            ..Default::default()
        };
        assert_eq!(
            fallback_input.effective_launch_path(),
            Some(Path::new(r"C:\Windows\System32\notepad.exe"))
        );

        // Branch C: all minimized -> restore ONLY the single most recently minimized window!
        let mut ops = MockOps::default();
        let out_c = execute_dock_click(
            &mut ops,
            &DockClickInput {
                app_id: "chrome".into(),
                is_running: true,
                is_foreground_app: false,
                windows: vec![
                    DockWindowInfo {
                        hwnd: 201,
                        is_minimized: true,
                        is_hidden: false,
                        last_active_seq: 1,
                        last_minimized_seq: 10,
                    },
                    DockWindowInfo {
                        hwnd: 202,
                        is_minimized: true,
                        is_hidden: false,
                        last_active_seq: 2,
                        last_minimized_seq: 99,
                    },
                ],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(out_c.restored_hwnds, vec![202]);
        assert_eq!(ops.restored, vec![202]);

        // Branch D: running, 0 windows -> reopen / launch.
        let mut ops = MockOps::default();
        let out_d = execute_dock_click(
            &mut ops,
            &DockClickInput {
                app_id: "finder".into(),
                launch_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
                is_running: true,
                is_foreground_app: false,
                windows: vec![],
                launch_anim_enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(out_d.should_bounce);
        assert_eq!(ops.launched.len(), 1);
    }

    #[test]
    fn modifier_matrix_precedence_hide_reveal_and_single_app_focus() {
        // 1. Ctrl/Win + Alt + Click -> SingleAppFocus (activates target AND hides others).
        let mut ops = MockOps::default();
        let out = execute_dock_click(
            &mut ops,
            &DockClickInput {
                app_id: "code".into(),
                is_running: true,
                is_foreground_app: false,
                windows: vec![DockWindowInfo::new(10)],
                other_apps_windows: vec![OtherAppWindows {
                    app_id: "chrome".into(),
                    windows: vec![DockWindowInfo::new(20), DockWindowInfo::new(21)],
                }],
                modifiers: DockModifiers {
                    ctrl: true,
                    alt: true,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ops.focused, vec![10]);
        assert_eq!(ops.hidden, vec![("chrome".into(), vec![20, 21])]);
        assert_eq!(out.hidden_hwnds, vec![20, 21]);

        // 2. Ctrl/Win + Click -> Reveal in Explorer.
        let mut ops = MockOps::default();
        let out_rev = execute_dock_click(
            &mut ops,
            &DockClickInput {
                app_id: "code".into(),
                exe_path: Some(PathBuf::from(r"C:\Apps\Code.exe")),
                modifiers: DockModifiers {
                    win: true,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ops.revealed, vec![PathBuf::from(r"C:\Apps\Code.exe")]);
        assert_eq!(
            out_rev.revealed_path,
            Some(PathBuf::from(r"C:\Apps\Code.exe"))
        );

        // 3. Alt + Click on foreground app -> Hide foreground & switch to previous app.
        let mut ops = MockOps::default();
        let out_alt = execute_dock_click(
            &mut ops,
            &DockClickInput {
                app_id: "code".into(),
                is_running: true,
                is_foreground_app: true,
                windows: vec![DockWindowInfo::new(10), DockWindowInfo::new(11)],
                previous_app_windows: vec![DockWindowInfo::new(30)],
                modifiers: DockModifiers {
                    alt: true,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ops.hidden, vec![("code".into(), vec![10, 11])]);
        assert_eq!(out_alt.focused_hwnd, Some(30));
    }

    #[test]
    fn format_launch_file_arguments_quotes_paths_cleanly() {
        let args = format_launch_file_arguments(&[
            PathBuf::from(r"C:\Users\Me\My Doc.txt"),
            PathBuf::from(r"D:\Work\plan.md"),
        ]);
        assert_eq!(args, r#""C:\Users\Me\My Doc.txt" "D:\Work\plan.md""#);
    }

    #[test]
    fn win32_hide_unhide_and_refused_hide_minimize_fallback_work_on_live_windows() {
        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use std::sync::mpsc;
        use windows::Win32::Foundation::LRESULT;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
            PostQuitMessage, RegisterClassExW, SW_SHOWNOACTIVATE, TranslateMessage, WINDOWPOS,
            WM_CLOSE, WM_DESTROY, WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_EX_NOACTIVATE,
            WS_OVERLAPPEDWINDOW,
        };

        unsafe extern "system" fn normal_wndproc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            match msg {
                WM_CLOSE => {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    LRESULT(0)
                }
                WM_DESTROY => LRESULT(0),
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }

        unsafe extern "system" fn veto_hide_wndproc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            match msg {
                WM_WINDOWPOSCHANGING if lparam.0 != 0 => {
                    let wp = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
                    wp.flags &= !SWP_HIDEWINDOW;
                    LRESULT(0)
                }
                WM_CLOSE => {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    LRESULT(0)
                }
                WM_DESTROY => {
                    unsafe { PostQuitMessage(0) };
                    LRESULT(0)
                }
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }

        let (tx, rx) = mpsc::channel::<(isize, isize)>();
        let join = thread::spawn(move || {
            let hinst = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
            let wc1 = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(normal_wndproc),
                hInstance: hinst.into(),
                lpszClassName: w!("RuneDockHideTestNormalWnd"),
                ..Default::default()
            };
            let wc2 = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(veto_hide_wndproc),
                hInstance: hinst.into(),
                lpszClassName: w!("RuneDockHideTestVetoWnd"),
                ..Default::default()
            };
            unsafe {
                let _ = RegisterClassExW(&wc1);
                let _ = RegisterClassExW(&wc2);
            }
            let h1 = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("RuneDockHideTestNormalWnd"),
                    w!("RuneHideTest"),
                    WS_OVERLAPPEDWINDOW,
                    -16_000,
                    -16_000,
                    240,
                    140,
                    None,
                    None,
                    Some(hinst.into()),
                    None,
                )
            }
            .expect("create normal test window");
            let h2 = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("RuneDockHideTestVetoWnd"),
                    w!("RuneHideTest"),
                    WS_OVERLAPPEDWINDOW,
                    -16_000,
                    -15_800,
                    240,
                    140,
                    None,
                    None,
                    Some(hinst.into()),
                    None,
                )
            }
            .expect("create veto test window");
            unsafe {
                let _ = ShowWindow(h1, SW_SHOWNOACTIVATE);
                let _ = ShowWindow(h2, SW_SHOWNOACTIVATE);
            }
            let _ = tx.send((h1.0 as isize, h2.0 as isize));

            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        });

        let (raw1, raw2) = rx.recv_timeout(Duration::from_secs(3)).expect("hwnds");
        let h1 = HWND(raw1 as *mut c_void);
        let h2 = HWND(raw2 as *mut c_void);
        assert!(unsafe { IsWindowVisible(h1) }.as_bool());
        assert!(unsafe { IsWindowVisible(h2) }.as_bool());

        let mut ops = Win32WindowActionOps;

        // 1. Standard hide + unhide roundtrip.
        let app1 = "test.dock.hide.live.roundtrip";
        ops.hide_app_windows(app1, &[raw1]).expect("hide normal");
        assert!(!unsafe { IsWindowVisible(h1) }.as_bool());
        assert_eq!(hidden_app_hwnds(app1), vec![raw1]);

        ops.unhide_windows(&[raw1]).expect("unhide normal");
        for _ in 0..20 {
            if unsafe { IsWindowVisible(h1) }.as_bool() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(unsafe { IsWindowVisible(h1) }.as_bool());
        assert!(hidden_app_hwnds(app1).is_empty());

        // 2. Window that vetoes SW_HIDE: must NOT remain falsely registered as hidden, and must
        //    gracefully fall back to minimizing (`IsIconic`).
        let app2 = "test.dock.hide.veto.fallback";
        ops.hide_app_windows(app2, &[raw2])
            .expect("veto hide falls back to minimize");
        assert!(hidden_app_hwnds(app2).is_empty());
        assert!(unsafe { IsIconic(h2) }.as_bool());

        // Tear down both test windows cleanly.
        unsafe {
            let _ = PostMessageW(Some(h1), 0x0010, WPARAM(0), LPARAM(0));
            let _ = PostMessageW(Some(h2), 0x0010, WPARAM(0), LPARAM(0));
        }
        let _ = join.join();
        clear_app_hidden_hwnds(&[raw1, raw2]);
    }

    #[test]
    fn live_win32_minimize_uses_syscommand_and_restore_roundtrips_cleanly() {
        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::mpsc;
        use windows::Win32::Foundation::LRESULT;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
            PostQuitMessage, RegisterClassExW, SC_MINIMIZE, SW_SHOWNOACTIVATE, TranslateMessage,
            WM_CLOSE, WM_DESTROY, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW, WS_POPUP,
        };

        static SAW_SC_MINIMIZE: AtomicBool = AtomicBool::new(false);
        static SC_RESTORE_COUNT: AtomicUsize = AtomicUsize::new(0);
        SAW_SC_MINIMIZE.store(false, Ordering::SeqCst);
        SC_RESTORE_COUNT.store(0, Ordering::SeqCst);

        unsafe extern "system" fn syscommand_wndproc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            match msg {
                WM_SYSCOMMAND if (wparam.0 & 0xFFF0) == (SC_MINIMIZE as usize) => {
                    SAW_SC_MINIMIZE.store(true, Ordering::SeqCst);
                    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
                }
                WM_SYSCOMMAND if (wparam.0 & 0xFFF0) == (SC_RESTORE as usize) => {
                    SC_RESTORE_COUNT.fetch_add(1, Ordering::SeqCst);
                    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
                }
                WM_CLOSE => {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    LRESULT(0)
                }
                WM_DESTROY => LRESULT(0),
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }

        unsafe extern "system" fn popup_wndproc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            match msg {
                WM_CLOSE => {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    LRESULT(0)
                }
                WM_DESTROY => {
                    unsafe { PostQuitMessage(0) };
                    LRESULT(0)
                }
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }

        let (tx, rx) = mpsc::channel::<(isize, isize)>();
        let join = thread::spawn(move || {
            let hinst = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
            let wc1 = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(syscommand_wndproc),
                hInstance: hinst.into(),
                lpszClassName: w!("RuneMinimizeSysCmdStdWnd"),
                ..Default::default()
            };
            let wc2 = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(popup_wndproc),
                hInstance: hinst.into(),
                lpszClassName: w!("RuneMinimizeSysCmdPopWnd"),
                ..Default::default()
            };
            unsafe {
                let _ = RegisterClassExW(&wc1);
                let _ = RegisterClassExW(&wc2);
            }
            let h_std = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("RuneMinimizeSysCmdStdWnd"),
                    w!("RuneMinTest"),
                    WS_OVERLAPPEDWINDOW,
                    -16_000,
                    -16_000,
                    240,
                    140,
                    None,
                    None,
                    Some(hinst.into()),
                    None,
                )
            }
            .expect("create standard window");
            let h_pop = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("RuneMinimizeSysCmdPopWnd"),
                    w!("RuneMinTest"),
                    WS_POPUP,
                    -16_000,
                    -15_700,
                    240,
                    140,
                    None,
                    None,
                    Some(hinst.into()),
                    None,
                )
            }
            .expect("create frameless popup window");
            unsafe {
                let _ = ShowWindow(h_std, SW_SHOWNOACTIVATE);
                let _ = ShowWindow(h_pop, SW_SHOWNOACTIVATE);
            }
            let _ = tx.send((h_std.0 as isize, h_pop.0 as isize));

            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        });

        let (raw_std, raw_pop) = rx.recv_timeout(Duration::from_secs(3)).expect("hwnds");
        let h_std = HWND(raw_std as *mut c_void);
        let h_pop = HWND(raw_pop as *mut c_void);

        // 1. Standard WS_SYSMENU window minimizes via posted `WM_SYSCOMMAND(SC_MINIMIZE)`.
        crate::controls::minimize_window(raw_std).expect("minimize standard window");
        for _ in 0..30 {
            if unsafe { IsIconic(h_std) }.as_bool() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            SAW_SC_MINIMIZE.load(Ordering::SeqCst),
            "minimize_window must post WM_SYSCOMMAND(SC_MINIMIZE) for cross-IL elevated app support"
        );
        assert!(unsafe { IsIconic(h_std) }.as_bool());

        // 2. Restoring via `restore_or_reopen_hwnd` clears `IsIconic` via a single `SC_RESTORE`
        //    without triggering relaunch or double-firing restore commands.
        let relaunched = restore_or_reopen_hwnd(raw_std, None).expect("restore standard window");
        assert!(!relaunched);
        assert!(!unsafe { IsIconic(h_std) }.as_bool());
        assert_eq!(
            SC_RESTORE_COUNT.load(Ordering::SeqCst),
            1,
            "restore_or_reopen_hwnd must deliver exactly one WM_SYSCOMMAND(SC_RESTORE)"
        );

        // 3. Frameless WS_POPUP without WS_SYSMENU falls back to ShowWindowAsync(SW_MINIMIZE).
        crate::controls::minimize_window(raw_pop).expect("minimize frameless popup window");
        for _ in 0..30 {
            if unsafe { IsIconic(h_pop) }.as_bool() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(unsafe { IsIconic(h_pop) }.as_bool());

        unsafe {
            let _ = PostMessageW(Some(h_std), 0x0010, WPARAM(0), LPARAM(0));
            let _ = PostMessageW(Some(h_pop), 0x0010, WPARAM(0), LPARAM(0));
        }
        let _ = join.join();
    }

    #[test]
    fn atomic_restore_single_command_never_double_fires_and_respects_fallbacks() {
        struct MockAtomicOps {
            valid: bool,
            iconic: bool,
            owner_pid: u32,
            hung: bool,
            fail_post_sc_restore: bool,
            calls: Vec<String>,
            sc_restore_calls: usize,
            show_window_async_calls: usize,
            activate_calls: usize,
        }

        impl AtomicRestoreOps for MockAtomicOps {
            fn is_window(&self, _hwnd: isize) -> bool {
                self.valid
            }
            fn is_iconic(&self, _hwnd: isize) -> bool {
                self.iconic
            }
            fn window_owner_pid(&self, _hwnd: isize) -> u32 {
                self.owner_pid
            }
            fn is_hung_app_window(&self, _hwnd: isize) -> bool {
                self.hung
            }
            fn allow_set_foreground_window(&mut self, owner_pid: u32) -> bool {
                self.calls.push(format!("allow_fg:{owner_pid}"));
                true
            }
            fn post_syscommand_restore(&mut self, hwnd: isize) -> Result<()> {
                self.sc_restore_calls += 1;
                self.calls.push(format!("post_sc_restore:{hwnd}"));
                if self.fail_post_sc_restore {
                    Err(ShellWin32Error::InvalidState("UIPI ERROR_ACCESS_DENIED".into()))
                } else {
                    Ok(())
                }
            }
            fn show_window_async_restore(&mut self, hwnd: isize) -> Result<()> {
                self.show_window_async_calls += 1;
                self.calls.push(format!("show_window_async_restore:{hwnd}"));
                Ok(())
            }
            fn activate_non_minimized_window(&mut self, hwnd: isize) -> Result<()> {
                self.activate_calls += 1;
                self.calls.push(format!("activate:{hwnd}"));
                Ok(())
            }
        }

        // Case 1: Normal minimized window -> AllowSetForegroundWindow + single PostMessageW(SC_RESTORE),
        //         0 ShowWindow/ShowWindowAsync calls!
        let mut ops_ok = MockAtomicOps {
            valid: true,
            iconic: true,
            owner_pid: 4242,
            hung: false,
            fail_post_sc_restore: false,
            calls: Vec::new(),
            sc_restore_calls: 0,
            show_window_async_calls: 0,
            activate_calls: 0,
        };
        let res = restore_minimized_window_atomic_with(&mut ops_ok, 0x1001).unwrap();
        assert_eq!(res, AtomicRestoreOutcome::SysCommandRestore);
        assert_eq!(ops_ok.sc_restore_calls, 1);
        assert_eq!(ops_ok.show_window_async_calls, 0);
        assert_eq!(ops_ok.activate_calls, 0);
        assert_eq!(
            ops_ok.calls,
            vec!["allow_fg:4242", "post_sc_restore:4097"]
        );

        // Case 2: PostMessageW fails (e.g. UIPI error) -> fallback to single ShowWindowAsync(SW_RESTORE).
        let mut ops_err = MockAtomicOps {
            valid: true,
            iconic: true,
            owner_pid: 5151,
            hung: false,
            fail_post_sc_restore: true,
            calls: Vec::new(),
            sc_restore_calls: 0,
            show_window_async_calls: 0,
            activate_calls: 0,
        };
        let res_err = restore_minimized_window_atomic_with(&mut ops_err, 0x1002).unwrap();
        assert_eq!(
            res_err,
            AtomicRestoreOutcome::FallbackShowWindowAsync {
                reason: RestoreFallbackReason::PostMessageFailed
            }
        );
        assert_eq!(ops_err.sc_restore_calls, 1);
        assert_eq!(ops_err.show_window_async_calls, 1);
        assert_eq!(
            ops_err.calls,
            vec![
                "allow_fg:5151",
                "post_sc_restore:4098",
                "show_window_async_restore:4098"
            ]
        );

        // Case 3: IsHungAppWindow == true -> skip PostMessageW, issue single ShowWindowAsync(SW_RESTORE).
        let mut ops_hung = MockAtomicOps {
            valid: true,
            iconic: true,
            owner_pid: 6262,
            hung: true,
            fail_post_sc_restore: false,
            calls: Vec::new(),
            sc_restore_calls: 0,
            show_window_async_calls: 0,
            activate_calls: 0,
        };
        let res_hung = restore_minimized_window_atomic_with(&mut ops_hung, 0x1003).unwrap();
        assert_eq!(
            res_hung,
            AtomicRestoreOutcome::FallbackShowWindowAsync {
                reason: RestoreFallbackReason::HungWindow
            }
        );
        assert_eq!(ops_hung.sc_restore_calls, 0);
        assert_eq!(ops_hung.show_window_async_calls, 1);
        assert_eq!(
            ops_hung.calls,
            vec!["allow_fg:6262", "show_window_async_restore:4099"]
        );

        // Case 4: Already non-minimized (IsIconic == false) -> ONLY activate, 0 restore commands.
        let mut ops_vis = MockAtomicOps {
            valid: true,
            iconic: false,
            owner_pid: 7373,
            hung: false,
            fail_post_sc_restore: false,
            calls: Vec::new(),
            sc_restore_calls: 0,
            show_window_async_calls: 0,
            activate_calls: 0,
        };
        let res_vis = restore_minimized_window_atomic_with(&mut ops_vis, 0x1004).unwrap();
        assert_eq!(res_vis, AtomicRestoreOutcome::AlreadyRestoredFocused);
        assert_eq!(ops_vis.sc_restore_calls, 0);
        assert_eq!(ops_vis.show_window_async_calls, 0);
        assert_eq!(ops_vis.activate_calls, 1);
        assert_eq!(ops_vis.calls, vec!["activate:4100"]);
    }

    #[test]
    fn order_minimize_hwnds_secondary_first_always_places_foreground_primary_last() {
        assert_eq!(order_minimize_hwnds_secondary_first(10, &[10]), vec![10]);
        assert_eq!(
            order_minimize_hwnds_secondary_first(10, &[10, 20, 30]),
            vec![30, 20, 10]
        );
        assert_eq!(
            order_minimize_hwnds_secondary_first(20, &[10, 20, 30, 20, 0]),
            vec![30, 10, 20]
        );
    }

}
