//! Lightweight UI-thread freeze watchdog and GDI/USER handle leak monitor.
//!
//! Runs a low-overhead background thread that wakes once every 5 seconds via `Condvar::wait_timeout`
//! (0% idle CPU, 0 bytes/s idle disk I/O) and checks:
//! 1. Whether the Rune UI message pump heartbeat (`LAST_UI_HEARTBEAT_MS`) has stalled for
//!    `> 4000 ms`, logging `CURRENT_UI_STAGE` into `%TEMP%\rune-mac-shell-freeze.log`.
//! 2. Live process GDI/USER handle counts via `GetGuiResources(GetCurrentProcess(), ...)`,
//!    warning if `GR_GDIOBJECTS > 500`.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use shell_win32::{get_process_resource_snapshot, log_warn};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetThreadDescription, OpenThread, THREAD_QUERY_INFORMATION,
};

use crate::os_services::raii_handles::{
    OwnedKernelHandle, OwnedLocalPwstr, query_thread_win32_start_address,
};

/// Maximum elapsed time without a UI heartbeat before the watchdog logs a freeze diagnostic.
pub const UI_FREEZE_THRESHOLD_MS: u64 = 4_000;
/// GDI object count threshold above which a handle leak warning is emitted.
pub const GDI_LEAK_WARN_THRESHOLD: u32 = 500;
/// NT kernel handle count threshold above which a kernel handle leak warning is emitted.
pub const NT_HANDLE_LEAK_WARN_THRESHOLD: u32 = 3_500;
/// Watchdog wake cadence (`5 seconds`, zero idle churn).
const WATCHDOG_INTERVAL: Duration = Duration::from_secs(5);
const FREEZE_LOG_THROTTLE_MS: u64 = 10_000;
const GDI_LOG_THROTTLE_MS: u64 = 30_000;

/// Diagnostic execution stage recorded around UI-thread callbacks so any stall identifies
/// the exact operation in `%TEMP%\rune-mac-shell-freeze.log`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiStage {
    Idle = 0,
    Startup = 1,
    Heartbeat = 2,
    StatusApply = 3,
    DockSync = 4,
    TraySync = 5,
    MenuBarTrigger = 6,
    MenuBarHoverSwitch = 7,
    PopoverShow = 8,
    PopoverClose = 9,
    SpotlightToggle = 10,
    SpotlightQuery = 11,
    DisplayChange = 12,
    BoundsSync = 13,
    WindowLifecycle = 14,
}

impl UiStage {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Startup => "Startup",
            Self::Heartbeat => "Heartbeat",
            Self::StatusApply => "StatusApply",
            Self::DockSync => "DockSync",
            Self::TraySync => "TraySync",
            Self::MenuBarTrigger => "MenuBarTrigger",
            Self::MenuBarHoverSwitch => "MenuBarHoverSwitch",
            Self::PopoverShow => "PopoverShow",
            Self::PopoverClose => "PopoverClose",
            Self::SpotlightToggle => "SpotlightToggle",
            Self::SpotlightQuery => "SpotlightQuery",
            Self::DisplayChange => "DisplayChange",
            Self::BoundsSync => "BoundsSync",
            Self::WindowLifecycle => "WindowLifecycle",
        }
    }

    pub const fn from_u8(raw: u8) -> &'static str {
        match raw {
            0 => Self::Idle.label(),
            1 => Self::Startup.label(),
            2 => Self::Heartbeat.label(),
            3 => Self::StatusApply.label(),
            4 => Self::DockSync.label(),
            5 => Self::TraySync.label(),
            6 => Self::MenuBarTrigger.label(),
            7 => Self::MenuBarHoverSwitch.label(),
            8 => Self::PopoverShow.label(),
            9 => Self::PopoverClose.label(),
            10 => Self::SpotlightToggle.label(),
            11 => Self::SpotlightQuery.label(),
            12 => Self::DisplayChange.label(),
            13 => Self::BoundsSync.label(),
            14 => Self::WindowLifecycle.label(),
            _ => "Unknown",
        }
    }
}

static PROCESS_START: OnceLock<Instant> = OnceLock::new();
static LAST_UI_HEARTBEAT_MS: AtomicU64 = AtomicU64::new(0);
static CURRENT_UI_STAGE: AtomicU8 = AtomicU8::new(UiStage::Idle as u8);
static UI_LOOP_STARTED: AtomicBool = AtomicBool::new(false);

/// Returns monotonic milliseconds since process start (always `>= 1` once initialized).
#[inline]
pub fn monotonic_now_ms() -> u64 {
    let start = PROCESS_START.get_or_init(Instant::now);
    (start.elapsed().as_millis() as u64).max(1)
}

/// Records an active UI-thread heartbeat timestamp in [`LAST_UI_HEARTBEAT_MS`].
#[inline]
pub fn record_ui_heartbeat() {
    LAST_UI_HEARTBEAT_MS.store(monotonic_now_ms(), Ordering::Release);
    UI_LOOP_STARTED.store(true, Ordering::Release);
}

/// RAII scope guard updating [`CURRENT_UI_STAGE`] and restoring the previous stage on drop.
pub struct UiStageGuard {
    prev: u8,
}

impl Drop for UiStageGuard {
    fn drop(&mut self) {
        CURRENT_UI_STAGE.store(self.prev, Ordering::Release);
    }
}

/// Sets [`CURRENT_UI_STAGE`] for the lifetime of the returned guard and refreshes the UI heartbeat.
#[inline]
pub fn enter_ui_stage(stage: UiStage) -> UiStageGuard {
    record_ui_heartbeat();
    let prev = CURRENT_UI_STAGE.swap(stage as u8, Ordering::AcqRel);
    UiStageGuard { prev }
}

/// Path to the freeze/handle-leak diagnostic log (`%TEMP%\rune-mac-shell-freeze.log`).
pub fn freeze_log_path() -> PathBuf {
    std::env::temp_dir().join("rune-mac-shell-freeze.log")
}

/// Evaluated diagnostic result for one watchdog sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchdogAlert {
    pub freeze_stale_ms: Option<u64>,
    pub stage_name: &'static str,
    pub gdi_leak_count: Option<u32>,
    pub gdi_objects: u32,
    pub user_objects: u32,
}

impl WatchdogAlert {
    #[inline]
    pub fn has_alert(&self) -> bool {
        self.freeze_stale_ms.is_some() || self.gdi_leak_count.is_some()
    }
}

/// Pure threshold evaluation for one watchdog sample (unit-testable without sleeping or I/O).
///
/// Note: When `stage_raw == UiStage::Idle as u8`, Rune's 0-FPS event loop intentionally blocks in
/// `MsgWaitForMultipleObjectsEx` (`ControlFlow::Wait`), so elapsed time since `last_heartbeat_ms`
/// is normal idle sleep rather than a UI stall and MUST NOT emit false-positive freeze log writes.
pub const fn evaluate_watchdog_sample(
    ui_started: bool,
    now_ms: u64,
    last_heartbeat_ms: u64,
    stage_raw: u8,
    gdi_objects: u32,
    user_objects: u32,
) -> WatchdogAlert {
    let stale = now_ms.saturating_sub(last_heartbeat_ms);
    let is_idle_stage = stage_raw == (UiStage::Idle as u8);
    let freeze_stale_ms = if ui_started && !is_idle_stage && stale > UI_FREEZE_THRESHOLD_MS {
        Some(stale)
    } else {
        None
    };
    let gdi_leak_count = if gdi_objects > GDI_LEAK_WARN_THRESHOLD {
        Some(gdi_objects)
    } else {
        None
    };
    WatchdogAlert {
        freeze_stale_ms,
        stage_name: UiStage::from_u8(stage_raw),
        gdi_leak_count,
        gdi_objects,
        user_objects,
    }
}

/// Maximum number of top thread-owning modules emitted in an `NT_HANDLE_HIGH` diagnostic line.
const THREAD_DIAG_TOP_MODULES: usize = 5;

/// Aggregated thread & owning-module summary sampled on-demand only when `NT_HANDLE_HIGH` fires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessThreadModuleSummary {
    pub total_threads: usize,
    pub unnamed_threads: usize,
    pub top_modules: Vec<(String, usize)>,
}

impl ProcessThreadModuleSummary {
    /// Formats `top_modules` compactly for single-line watchdog logs (e.g. `amdxx64.dll:32,ntdll.dll:9`).
    pub fn format_top_modules(&self) -> String {
        if self.top_modules.is_empty() {
            return "none".to_string();
        }
        let mut out = String::new();
        for (idx, (name, count)) in self.top_modules.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(name);
            out.push(':');
            out.push_str(&count.to_string());
        }
        out
    }
}

/// Pure deterministic aggregation helper ranking `(is_unnamed, module_name)` thread samples by
/// descending thread count (breaking ties alphabetically) and truncating to `top_n` modules.
pub fn summarize_thread_modules(
    entries: &[(bool, String)],
    top_n: usize,
) -> ProcessThreadModuleSummary {
    let mut unnamed_threads = 0usize;
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (is_unnamed, module) in entries {
        if *is_unnamed {
            unnamed_threads += 1;
        }
        let key = if module.is_empty() {
            "?".to_string()
        } else {
            module.clone()
        };
        *counts.entry(key).or_insert(0) += 1;
    }
    let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(top_n);
    ProcessThreadModuleSummary {
        total_threads: entries.len(),
        unnamed_threads,
        top_modules: ranked,
    }
}

/// On-demand diagnostic snapshot attributing current-process threads to their start-address DLL
/// modules via `ToolHelp32` + `NtQueryInformationThread`. Invoked strictly inside throttled
/// `NT_HANDLE_HIGH` warnings (0 overhead during healthy operation, 100% RAII handle cleanup).
pub fn sample_process_thread_modules(top_n: usize) -> ProcessThreadModuleSummary {
    let pid = unsafe { GetCurrentProcessId() };
    let mut modules: Vec<(usize, usize, String)> = Vec::new();
    if let Ok(raw_snap) = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid) }
        && let Some(snap) = OwnedKernelHandle::from_valid(raw_snap)
    {
        let mut me = MODULEENTRY32W {
            dwSize: size_of::<MODULEENTRY32W>() as u32,
            ..Default::default()
        };
        if unsafe { Module32FirstW(snap.raw(), &mut me) }.is_ok() {
            loop {
                let end = me
                    .szModule
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(me.szModule.len());
                let name = String::from_utf16_lossy(&me.szModule[..end]);
                modules.push((me.modBaseAddr as usize, me.modBaseSize as usize, name));
                if unsafe { Module32NextW(snap.raw(), &mut me) }.is_err() {
                    break;
                }
            }
        }
    }

    let mut entries: Vec<(bool, String)> = Vec::new();
    if let Ok(raw_snap) = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }
        && let Some(snap) = OwnedKernelHandle::from_valid(raw_snap)
    {
        let mut te = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        if unsafe { Thread32First(snap.raw(), &mut te) }.is_ok() {
            loop {
                if te.th32OwnerProcessID == pid {
                    let mut is_unnamed = true;
                    let mut module_name = String::from("?");
                    if let Ok(raw_th) =
                        unsafe { OpenThread(THREAD_QUERY_INFORMATION, false, te.th32ThreadID) }
                        && let Some(th) = OwnedKernelHandle::from_valid(raw_th)
                    {
                        if let Ok(pwstr) = unsafe { GetThreadDescription(th.raw()) } {
                            is_unnamed = OwnedLocalPwstr::from_raw(pwstr)
                                .map(|desc| desc.to_string_lossy().is_empty())
                                .unwrap_or(true);
                        }
                        if let Some(start_addr) = query_thread_win32_start_address(th.raw()) {
                            for (base, size, mname) in &modules {
                                if start_addr >= *base && start_addr < base.saturating_add(*size) {
                                    module_name = mname.clone();
                                    break;
                                }
                            }
                        }
                    }
                    entries.push((is_unnamed, module_name));
                }
                if unsafe { Thread32Next(snap.raw(), &mut te) }.is_err() {
                    break;
                }
            }
        }
    }

    summarize_thread_modules(&entries, top_n)
}

fn append_freeze_log_line(line: &str) {
    let path = freeze_log_path();
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(file, "[unix={unix_secs} pid={}] {line}", std::process::id());
    }
}

/// RAII handle for the 5-second background UI freeze & GDI/USER handle-leak watchdog thread.
pub struct ShellWatchdog {
    stop: Arc<(Mutex<bool>, Condvar)>,
    join_handle: Option<JoinHandle<()>>,
}

impl ShellWatchdog {
    /// Starts the background watchdog thread (`shell-app-watchdog`).
    pub fn start() -> std::io::Result<Self> {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let stop_bg = Arc::clone(&stop);

        let join_handle = thread::Builder::new()
            .name("shell-app-watchdog".into())
            .spawn(move || {
                let (lock, cv) = &*stop_bg;
                let mut last_freeze_log_ms: u64 = 0;
                let mut last_gdi_log_ms: u64 = 0;
                let mut last_nt_log_ms: u64 = 0;
                let mut peak_gdi_warned: u32 = 0;
                let mut peak_nt_warned: u32 = 0;

                loop {
                    let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if *stopped {
                        break;
                    }
                    let (guard, _) = cv
                        .wait_timeout(stopped, WATCHDOG_INTERVAL)
                        .unwrap_or_else(|e| e.into_inner());
                    stopped = guard;
                    if *stopped {
                        break;
                    }
                    drop(stopped);

                    let now_ms = monotonic_now_ms();
                    let ui_started = UI_LOOP_STARTED.load(Ordering::Acquire);
                    let last_hb = LAST_UI_HEARTBEAT_MS.load(Ordering::Acquire);
                    let stage_raw = CURRENT_UI_STAGE.load(Ordering::Acquire);
                    let res = get_process_resource_snapshot();

                    let alert = evaluate_watchdog_sample(
                        ui_started,
                        now_ms,
                        last_hb,
                        stage_raw,
                        res.gdi_objects,
                        res.user_objects,
                    );
                    let private_kb = res.private_bytes / 1024;

                    if res.kernel_handles > NT_HANDLE_LEAK_WARN_THRESHOLD
                        && (last_nt_log_ms == 0
                            || res.kernel_handles > peak_nt_warned + 100
                            || now_ms.saturating_sub(last_nt_log_ms) >= GDI_LOG_THROTTLE_MS)
                    {
                        last_nt_log_ms = now_ms;
                        peak_nt_warned = peak_nt_warned.max(res.kernel_handles);
                        let thread_diag = sample_process_thread_modules(THREAD_DIAG_TOP_MODULES);
                        let msg = format!(
                            "NT_HANDLE_HIGH handles={} gdi={} user={} private_kb={private_kb} threshold={NT_HANDLE_LEAK_WARN_THRESHOLD} stage={} threads={} unnamed={} top_mods={}",
                            res.kernel_handles,
                            res.gdi_objects,
                            res.user_objects,
                            alert.stage_name,
                            thread_diag.total_threads,
                            thread_diag.unnamed_threads,
                            thread_diag.format_top_modules(),
                        );
                        append_freeze_log_line(&msg);
                        log_warn(msg);
                    }

                    if !alert.has_alert() {
                        continue;
                    }

                    if let Some(stale_ms) = alert.freeze_stale_ms
                        && (last_freeze_log_ms == 0
                            || now_ms.saturating_sub(last_freeze_log_ms) >= FREEZE_LOG_THROTTLE_MS)
                    {
                        last_freeze_log_ms = now_ms;
                        let msg = format!(
                            "UI_FREEZE_DETECTED stale_ms={stale_ms} stage={} gdi={} user={} handles={} private_kb={private_kb}",
                            alert.stage_name, alert.gdi_objects, alert.user_objects, res.kernel_handles
                        );
                        append_freeze_log_line(&msg);
                        log_warn(msg);
                    }

                    if let Some(gdi) = alert.gdi_leak_count
                        && (last_gdi_log_ms == 0
                            || gdi > peak_gdi_warned + 50
                            || now_ms.saturating_sub(last_gdi_log_ms) >= GDI_LOG_THROTTLE_MS)
                    {
                        last_gdi_log_ms = now_ms;
                        peak_gdi_warned = peak_gdi_warned.max(gdi);
                        let msg = format!(
                            "GDI_HANDLE_HIGH gdi={} user={} handles={} private_kb={private_kb} threshold={GDI_LEAK_WARN_THRESHOLD} stage={}",
                            alert.gdi_objects, alert.user_objects, res.kernel_handles, alert.stage_name
                        );
                        append_freeze_log_line(&msg);
                        log_warn(msg);
                    }
                }
            })?;

        Ok(Self {
            stop,
            join_handle: Some(join_handle),
        })
    }
}

impl Drop for ShellWatchdog {
    fn drop(&mut self) {
        let (lock, cv) = &*self.stop;
        if let Ok(mut stopped) = lock.lock() {
            *stopped = true;
            cv.notify_all();
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watchdog_sample_detects_ui_freeze_and_gdi_leak_thresholds() {
        // Healthy sample: within 4000ms and GDI <= 500 -> no alerts.
        let ok = evaluate_watchdog_sample(true, 10_000, 6_000, UiStage::Idle as u8, 120, 45);
        assert!(!ok.has_alert());
        assert_eq!(ok.freeze_stale_ms, None);
        assert_eq!(ok.gdi_leak_count, None);

        // Before UI loop starts: never false-positives on startup delay.
        let startup = evaluate_watchdog_sample(false, 20_000, 0, UiStage::Startup as u8, 100, 20);
        assert!(!startup.has_alert());

        // Freeze > 4000ms exposes exact UI stage name.
        let frozen = evaluate_watchdog_sample(
            true,
            15_000,
            10_500,
            UiStage::PopoverShow as u8,
            140,
            40,
        );
        assert!(frozen.has_alert());
        assert_eq!(frozen.freeze_stale_ms, Some(4_500));
        assert_eq!(frozen.stage_name, "PopoverShow");
        assert_eq!(frozen.gdi_leak_count, None);

        // 0-FPS idle sleep (> 4000ms in UiStage::Idle) MUST NOT false-positive as a UI freeze.
        let idle_sleep =
            evaluate_watchdog_sample(true, 120_000, 5_000, UiStage::Idle as u8, 120, 45);
        assert!(!idle_sleep.has_alert());
        assert_eq!(idle_sleep.freeze_stale_ms, None);

        // GDI handle count > 500 triggers leak warning even while idle.
        let leak = evaluate_watchdog_sample(true, 15_000, 14_800, UiStage::TraySync as u8, 501, 60);
        assert!(leak.has_alert());
        assert_eq!(leak.freeze_stale_ms, None);
        assert_eq!(leak.gdi_leak_count, Some(501));
    }

    #[test]
    fn ui_stage_guard_restores_previous_stage_across_nested_scopes() {
        CURRENT_UI_STAGE.store(UiStage::Idle as u8, Ordering::Release);
        {
            let _outer = enter_ui_stage(UiStage::MenuBarTrigger);
            assert_eq!(
                CURRENT_UI_STAGE.load(Ordering::Acquire),
                UiStage::MenuBarTrigger as u8
            );
            {
                let _inner = enter_ui_stage(UiStage::PopoverShow);
                assert_eq!(
                    CURRENT_UI_STAGE.load(Ordering::Acquire),
                    UiStage::PopoverShow as u8
                );
            }
            assert_eq!(
                CURRENT_UI_STAGE.load(Ordering::Acquire),
                UiStage::MenuBarTrigger as u8
            );
        }
        assert_eq!(CURRENT_UI_STAGE.load(Ordering::Acquire), UiStage::Idle as u8);
    }

    #[test]
    fn summarize_thread_modules_ranks_and_formats_deterministically() {
        let samples = vec![
            (true, "ntdll.dll".to_string()),
            (true, "amdxx64.dll".to_string()),
            (true, "amdxx64.dll".to_string()),
            (true, "amdxx64.dll".to_string()),
            (false, "shell-app.exe".to_string()),
            (false, "ucrtbase.dll".to_string()),
            (false, "ucrtbase.dll".to_string()),
            (true, "combase.dll".to_string()),
            (true, "".to_string()),
        ];

        let summary = summarize_thread_modules(&samples, 3);
        assert_eq!(summary.total_threads, 9);
        assert_eq!(summary.unnamed_threads, 6);
        assert_eq!(
            summary.top_modules,
            vec![
                ("amdxx64.dll".to_string(), 3),
                ("ucrtbase.dll".to_string(), 2),
                ("?".to_string(), 1),
            ]
        );
        assert_eq!(summary.format_top_modules(), "amdxx64.dll:3,ucrtbase.dll:2,?:1");

        let empty = summarize_thread_modules(&[], 5);
        assert_eq!(empty.total_threads, 0);
        assert_eq!(empty.unnamed_threads, 0);
        assert_eq!(empty.format_top_modules(), "none");
    }

    #[test]
    fn sample_process_thread_modules_returns_live_threads_without_handle_leak() {
        // Warm once so any one-time Win32 loader/snapshot caches settle before checking delta.
        let first = sample_process_thread_modules(5);
        assert!(first.total_threads >= 1);
        assert!(!first.top_modules.is_empty());

        let mut min_delta = isize::MAX;
        let mut last_pair = (0u32, 0u32);
        for _ in 0..3 {
            let before = get_process_resource_snapshot();
            for _ in 0..20 {
                let diag = sample_process_thread_modules(5);
                assert!(diag.total_threads >= 1);
                assert!(diag.top_modules.len() <= 5);
            }
            let after = get_process_resource_snapshot();
            let delta = after.kernel_handles as isize - before.kernel_handles as isize;
            last_pair = (before.kernel_handles, after.kernel_handles);
            min_delta = min_delta.min(delta);
            if min_delta <= 8 {
                break;
            }
        }
        // Repeated diagnostic sampling must release every ToolHelp snapshot and OpenThread handle.
        assert!(
            min_delta <= 8,
            "sample_process_thread_modules leaked kernel handles across all trials: min_delta={min_delta}, last=({}, {})",
            last_pair.0,
            last_pair.1
        );
    }
}
