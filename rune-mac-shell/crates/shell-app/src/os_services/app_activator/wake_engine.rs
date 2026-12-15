//! Three-stage non-spawning wake pipeline (`execute_activate_or_launch`) and [`AppActivationBackend`].

use std::collections::HashSet;
use std::time::{Duration, Instant};

use super::guards::{MainWindowRecord, PendingLaunchGuard};
use super::identity::{
    AppExemption, AppIdentityKey, AppTargetSpec, classify_app_exemption,
    is_multi_instance_im_blocklisted, target_lookup_keys,
};
use super::window_filter::{
    HiddenWindowCandidate, ShowWindowCmd, TrayWakeTarget, WindowPlacementInfo,
    is_known_main_window_class, is_safe_hidden_main_window_candidate,
    is_tray_left_click_non_window_utility,
};

const BLINKING_TRAY_WAIT: Duration = Duration::from_millis(90);
const CACHED_HWND_UIPI_WAIT: Duration = Duration::from_millis(65);
const TRAY_POLL_STEP: Duration = Duration::from_millis(25);
const TRAY_LEFT_CLICK_POLL_STEPS: usize = 7;
const TRAY_DOUBLE_CLICK_POLL_STEPS: usize = 9;
const HIDDEN_HEURISTIC_WAIT: Duration = Duration::from_millis(80);

/// Deterministic outcome produced by [`execute_activate_or_launch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivationOutcome {
    LaunchedNewInstanceForced,
    ActivatedUwpApplication,
    SuppressedByPendingLaunchGuard,
    ColdLaunchedNewProcess,
    WokenViaBlinkingTray { hwnd: isize },
    WokenViaCachedHwnd { hwnd: isize },
    WokenViaTrayClick { hwnd: isize },
    WokenViaTrayDoubleClick { hwnd: isize },
    WokenViaTrayMenu,
    WokenViaHiddenHeuristic { hwnd: isize },
    FallbackLaunchedIpcSingleInstance,
    BlockedMultiInstanceImRespawn,
    WakeDispatchedNoSpawn,
}

/// Trait abstracting Win32 window, tray, sleep, and launch calls for deterministic unit tests.
pub trait AppActivationBackend {
    fn is_window(&self, hwnd: isize) -> bool;
    fn is_window_visible(&self, hwnd: isize) -> bool;
    fn is_window_iconic(&self, hwnd: isize) -> bool;
    /// `true` when the shell itself hid `hwnd` (`Alt+Click` / `Hide Others`), not its own app.
    fn is_hidden_by_shell(&self, hwnd: isize) -> bool;
    fn get_window_placement(&self, hwnd: isize) -> WindowPlacementInfo;
    fn force_grant_foreground(&mut self, hwnd: isize, pid: u32) -> bool;
    fn post_syscommand_restore(&mut self, hwnd: isize) -> bool;
    fn show_window_async(&mut self, hwnd: isize, cmd: ShowWindowCmd) -> bool;
    fn set_foreground_window(&mut self, hwnd: isize) -> bool;
    fn find_visible_top_level_window_for_pids(&self, pids: &[u32]) -> Option<isize>;
    fn is_native_popup_menu_open(&self) -> bool;
    fn snapshot_process_visible_popups(&self, pids: &[u32]) -> HashSet<isize>;
    fn detect_hijacked_tray_menu(
        &self,
        pids: &[u32],
        tray: &TrayWakeTarget,
        baseline_popups: &HashSet<isize>,
    ) -> bool;
    fn cancel_tray_popup_menu(&mut self, tray: &TrayWakeTarget);
    fn enumerate_hidden_root_windows(&self, pids: &[u32]) -> Vec<HiddenWindowCandidate>;
    fn send_tray_left_click(&mut self, tray: &TrayWakeTarget) -> bool;
    fn send_tray_double_click(&mut self, tray: &TrayWakeTarget) -> bool;
    fn sleep(&mut self, dur: Duration);
    fn spawn_new_process(&mut self, target: &AppTargetSpec) -> Result<(), String>;
    fn activate_uwp_aumid(&mut self, aumid: &str) -> Result<(), String>;
}

/// Step 1A: Blinking tray icon (unread WeChat / QQ notification) takes top priority.
fn try_step1a_blinking_tray<B: AppActivationBackend + ?Sized>(
    matching_tray: Option<&TrayWakeTarget>,
    non_window_tray_utility: bool,
    matching_pids: &[u32],
    keys: &[AppIdentityKey],
    tray_left_clicked: &mut bool,
    tray_single_click_hijacked: &mut HashSet<AppIdentityKey>,
    backend: &mut B,
) -> Option<ActivationOutcome> {
    if let Some(tray) = matching_tray
        && tray.is_blinking
        && !non_window_tray_utility
    {
        let baseline_popups = backend.snapshot_process_visible_popups(matching_pids);
        if backend.send_tray_left_click(tray) {
            *tray_left_clicked = true;
            backend.sleep(BLINKING_TRAY_WAIT);
            if let Some(hwnd) = backend.find_visible_top_level_window_for_pids(matching_pids) {
                return Some(ActivationOutcome::WokenViaBlinkingTray { hwnd });
            }
            if backend.detect_hijacked_tray_menu(matching_pids, tray, &baseline_popups) {
                backend.cancel_tray_popup_menu(tray);
                for k in keys {
                    tray_single_click_hijacked.insert(k.clone());
                }
            }
        }
    }
    None
}

fn poll_for_visible_window<B: AppActivationBackend + ?Sized>(
    matching_pids: &[u32],
    steps: usize,
    backend: &mut B,
) -> Option<isize> {
    for _ in 0..steps {
        backend.sleep(TRAY_POLL_STEP);
        if let Some(hwnd) = backend.find_visible_top_level_window_for_pids(matching_pids) {
            return Some(hwnd);
        }
    }
    None
}

/// Step 1C: Anti-hijack tray left click (25 ms incremental poll up to ~175 ms -> cancel accidental
/// menu + blacklist -> `WM_LBUTTONDBLCLK` 25 ms poll up to ~225 ms). Also serves as UIPI
/// penetration relay when Step 1B failed.
fn try_step1c_tray_clicks<B: AppActivationBackend + ?Sized>(
    matching_tray: Option<&TrayWakeTarget>,
    non_window_tray_utility: bool,
    tray_left_clicked: bool,
    matching_pids: &[u32],
    keys: &[AppIdentityKey],
    tray_single_click_hijacked: &mut HashSet<AppIdentityKey>,
    backend: &mut B,
) -> Option<ActivationOutcome> {
    let already_hijacked = keys
        .iter()
        .any(|k| tray_single_click_hijacked.contains(k));
    if let Some(tray) = matching_tray
        && !non_window_tray_utility
    {
        if !tray_left_clicked && !already_hijacked {
            let baseline_popups = backend.snapshot_process_visible_popups(matching_pids);
            if backend.send_tray_left_click(tray) {
                if let Some(hwnd) =
                    poll_for_visible_window(matching_pids, TRAY_LEFT_CLICK_POLL_STEPS, backend)
                {
                    return Some(ActivationOutcome::WokenViaTrayClick { hwnd });
                }
                if backend.detect_hijacked_tray_menu(matching_pids, tray, &baseline_popups) {
                    backend.cancel_tray_popup_menu(tray);
                    for k in keys {
                        tray_single_click_hijacked.insert(k.clone());
                    }
                } else if backend.is_native_popup_menu_open() {
                    return Some(ActivationOutcome::WokenViaTrayMenu);
                }
            }
        }
        if backend.send_tray_double_click(tray)
            && let Some(hwnd) =
                poll_for_visible_window(matching_pids, TRAY_DOUBLE_CLICK_POLL_STEPS, backend)
        {
            return Some(ActivationOutcome::WokenViaTrayDoubleClick { hwnd });
        }
    }
    None
}

/// Step 1D: Strict whitelist heuristic over hidden root top-level windows.
/// Returns `(outcome, no_safe_hidden_candidates)` so Step 1E knows whether any candidate existed.
fn try_step1d_hidden_heuristic<B: AppActivationBackend + ?Sized>(
    im_blocklisted: bool,
    matching_pids: &[u32],
    backend: &mut B,
) -> (Option<ActivationOutcome>, bool) {
    let mut safe_hidden: Vec<HiddenWindowCandidate> = backend
        .enumerate_hidden_root_windows(matching_pids)
        .into_iter()
        .filter(|c| {
            is_safe_hidden_main_window_candidate(c)
                && (!im_blocklisted || is_known_main_window_class(&c.class_name))
        })
        .collect();
    safe_hidden.sort_by_key(|c| {
        let area = i64::from(c.normal_width).saturating_mul(i64::from(c.normal_height));
        (
            std::cmp::Reverse(is_known_main_window_class(&c.class_name)),
            std::cmp::Reverse(area),
        )
    });

    if let Some(best) = safe_hidden.first() {
        let wp = backend.get_window_placement(best.hwnd);
        let _ = backend.force_grant_foreground(best.hwnd, best.pid);
        let cmd = if wp.show_cmd_maximized || wp.restore_to_maximized {
            ShowWindowCmd::ShowMaximized
        } else {
            ShowWindowCmd::ShowNormal
        };
        let _ = backend.show_window_async(best.hwnd, cmd);
        let _ = backend.set_foreground_window(best.hwnd);
        backend.sleep(HIDDEN_HEURISTIC_WAIT);
        if backend.is_window_visible(best.hwnd) {
            return (
                Some(ActivationOutcome::WokenViaHiddenHeuristic { hwnd: best.hwnd }),
                false,
            );
        }
        if let Some(hwnd) = backend.find_visible_top_level_window_for_pids(matching_pids) {
            return (
                Some(ActivationOutcome::WokenViaHiddenHeuristic { hwnd }),
                false,
            );
        }
    }

    (None, safe_hidden.is_empty())
}

/// Executes the Module 2 & 3 activation/wake/launch decision flow against `backend`.
#[allow(clippy::too_many_arguments)]
pub fn execute_activate_or_launch<B: AppActivationBackend + ?Sized>(
    target: &AppTargetSpec,
    force_new_instance: bool,
    now: Instant,
    cached_main: Option<MainWindowRecord>,
    matching_pids: &[u32],
    matching_tray: Option<&TrayWakeTarget>,
    pending_guard: &mut PendingLaunchGuard,
    tray_single_click_hijacked: &mut HashSet<AppIdentityKey>,
    backend: &mut B,
) -> ActivationOutcome {
    let keys = target_lookup_keys(target);
    let exemption = classify_app_exemption(target);

    if force_new_instance {
        if let AppExemption::UwpPackaged { ref aumid } = exemption
            && !aumid.is_empty()
        {
            let _ = backend.activate_uwp_aumid(aumid);
            return ActivationOutcome::LaunchedNewInstanceForced;
        }
        let _ = backend.spawn_new_process(target);
        return ActivationOutcome::LaunchedNewInstanceForced;
    }

    match &exemption {
        AppExemption::UwpPackaged { aumid } => {
            if !aumid.is_empty() {
                let _ = backend.activate_uwp_aumid(aumid);
            } else {
                let _ = backend.spawn_new_process(target);
            }
            return ActivationOutcome::ActivatedUwpApplication;
        }
        AppExemption::Explorer
        | AppExemption::TerminalShell
        | AppExemption::MultiWindowBrowser => {
            if !pending_guard.try_acquire_any(&keys, now) {
                return ActivationOutcome::SuppressedByPendingLaunchGuard;
            }
            let _ = backend.spawn_new_process(target);
            return ActivationOutcome::ColdLaunchedNewProcess;
        }
        AppExemption::None => {}
    }

    if matching_pids.is_empty() {
        if !pending_guard.try_acquire_any(&keys, now) {
            return ActivationOutcome::SuppressedByPendingLaunchGuard;
        }
        let _ = backend.spawn_new_process(target);
        return ActivationOutcome::ColdLaunchedNewProcess;
    }

    // Stage 1 — Zero duplicate process spawns while an instance is already alive!
    let mut tray_left_clicked = false;
    let non_window_tray_utility = matching_tray.is_some_and(|t| {
        is_tray_left_click_non_window_utility(&t.exe_name)
            || target
                .exe_path
                .as_deref()
                .and_then(|p| p.to_str())
                .is_some_and(is_tray_left_click_non_window_utility)
    });

    if let Some(outcome) = try_step1a_blinking_tray(
        matching_tray,
        non_window_tray_utility,
        matching_pids,
        &keys,
        &mut tray_left_clicked,
        tray_single_click_hijacked,
        backend,
    ) {
        return outcome;
    }

    // Step 1B: Precisely restore cached `last_known_main_hwnd`. Wait 65 ms and strictly require
    // `IsWindowVisible && !IsIconic` (if UIPI silently dropped the call, penetrate cleanly into
    // Step 1C's Explorer ToolbarWindow32 relay instead of returning early or spawning).
    //
    // A cached window the app hid itself (close-to-tray `SW_HIDE`) is deferred until after Step 1C
    // while its tray icon can wake it: an external `ShowWindowAsync` maps the HWND without the
    // app's own show path, so Qt (WeChat 4.x) keeps it logically hidden, never repaints it, and the
    // window freezes on its last frame while still taking clicks.
    let tray_can_wake = matching_tray.is_some() && !non_window_tray_utility;
    let mut has_valid_cached_hwnd = false;
    let mut deferred_cached_main = None;
    if let Some(rec) = cached_main
        && backend.is_window(rec.hwnd)
    {
        has_valid_cached_hwnd = true;
        let hidden_by_app =
            !backend.is_window_visible(rec.hwnd) && !backend.is_hidden_by_shell(rec.hwnd);
        if tray_can_wake && hidden_by_app {
            deferred_cached_main = Some(rec);
        } else if wake_cached_main_window(backend, rec) {
            return ActivationOutcome::WokenViaCachedHwnd { hwnd: rec.hwnd };
        }
    }

    if let Some(outcome) = try_step1c_tray_clicks(
        matching_tray,
        non_window_tray_utility,
        tray_left_clicked,
        matching_pids,
        &keys,
        tray_single_click_hijacked,
        backend,
    ) {
        return outcome;
    }

    // Step 1B (deferred): the tray icon did not bring the self-hidden cached window back, so show
    // it directly as the last resort before the Step 1D heuristic.
    if let Some(rec) = deferred_cached_main
        && wake_cached_main_window(backend, rec)
    {
        return ActivationOutcome::WokenViaCachedHwnd { hwnd: rec.hwnd };
    }

    let im_blocklisted = is_multi_instance_im_blocklisted(target);
    let (step1d_outcome, no_safe_hidden) =
        try_step1d_hidden_heuristic(im_blocklisted, matching_pids, backend);
    if let Some(outcome) = step1d_outcome {
        return outcome;
    }

    // Step 1E: Terminal fallback distinguishing multi-instance IM clients from CreateMutex IPC apps:
    // - If a live main window still exists (`has_valid_cached_hwnd`) or hidden main candidates were
    //   found (`!no_safe_hidden`), NEVER spawn a second process.
    // - When zero main/hidden windows exist (e.g. Steam destroyed its window & ignored tray clicks),
    //   block `MULTI_INSTANCE_IM_BLOCKLIST` (WeChat/QQ/TIM -> zero spawns) while allowing
    //   single-instance IPC apps (`steam.exe`, `code.exe`, etc.) one relaunch via their Mutex.
    if !has_valid_cached_hwnd && no_safe_hidden {
        if im_blocklisted {
            return ActivationOutcome::BlockedMultiInstanceImRespawn;
        }
        if !pending_guard.try_acquire_any(&keys, now) {
            return ActivationOutcome::SuppressedByPendingLaunchGuard;
        }
        let _ = backend.spawn_new_process(target);
        return ActivationOutcome::FallbackLaunchedIpcSingleInstance;
    }

    ActivationOutcome::WakeDispatchedNoSpawn
}

/// Step 1B body: restores (iconic), shows (hidden), or focuses cached `rec`, then reports whether
/// it is visible and non-minimized after [`CACHED_HWND_UIPI_WAIT`].
fn wake_cached_main_window<B: AppActivationBackend + ?Sized>(
    backend: &mut B,
    rec: MainWindowRecord,
) -> bool {
    let wp = backend.get_window_placement(rec.hwnd);
    let _ = backend.force_grant_foreground(rec.hwnd, rec.pid);

    if backend.is_window_iconic(rec.hwnd) {
        let _ = backend.post_syscommand_restore(rec.hwnd);
        let _ = backend.set_foreground_window(rec.hwnd);
    } else if !backend.is_window_visible(rec.hwnd) {
        let cmd = if wp.show_cmd_maximized || wp.restore_to_maximized {
            ShowWindowCmd::ShowMaximized
        } else {
            ShowWindowCmd::ShowNormal
        };
        let _ = backend.show_window_async(rec.hwnd, cmd);
        let _ = backend.set_foreground_window(rec.hwnd);
    } else {
        let _ = backend.set_foreground_window(rec.hwnd);
    }

    backend.sleep(CACHED_HWND_UIPI_WAIT);
    backend.is_window_visible(rec.hwnd) && !backend.is_window_iconic(rec.hwnd)
}
