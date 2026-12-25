//! Production Win32 wake backend and high-level async Dock / Launcher entry points.

use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowPlacement, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    PostMessageW, SC_RESTORE, SW_SHOWMAXIMIZED, SW_SHOWNORMAL, SetForegroundWindow,
    ShowWindowAsync, WINDOWPLACEMENT, WM_CANCELMODE, WM_SYSCOMMAND, WPF_RESTORETOMAXIMIZED,
};

use crate::state::ShellRuntime;
use shell_win32::{
    DockAppEntry, LaunchResult, TrayClickKind, allow_set_foreground_window_any,
    cancel_previous_tray_menu_owner, force_grant_window_foreground, is_native_popup_menu_open,
    launch_path_deelevated_with_result, normalize_path_key, open_settings_uri, quit_pids_safely,
};

use super::identity::{AppExemption, AppTargetSpec, classify_app_exemption, target_lookup_keys};
use super::process_match::{
    match_running_app_pids, resolve_matching_tray_and_pids, snapshot_current_session_processes,
};
use super::wake_engine::{ActivationOutcome, AppActivationBackend, execute_activate_or_launch};
use super::window_filter::{
    HiddenWindowCandidate, ShowWindowCmd, TrayWakeTarget, WindowPlacementInfo,
    enumerate_hidden_root_windows_for_pids, find_visible_main_window_in_pids,
    snapshot_visible_popup_windows_for_pids,
};

// ---------------------------------------------------------------------------
// Production Win32 Backend
// ---------------------------------------------------------------------------

struct Win32AppActivationBackend<'a> {
    runtime: Option<&'a Arc<ShellRuntime>>,
    source: &'static str,
    tx_id: Option<u64>,
}

impl AppActivationBackend for Win32AppActivationBackend<'_> {
    fn is_window(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut c_void))) }.as_bool()
    }

    fn is_window_visible(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsWindowVisible(HWND(hwnd as *mut c_void)) }.as_bool()
    }

    fn is_window_iconic(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsIconic(HWND(hwnd as *mut c_void)) }.as_bool()
    }

    fn is_hidden_by_shell(&self, hwnd: isize) -> bool {
        shell_win32::is_hwnd_app_hidden(hwnd)
    }

    fn get_window_placement(&self, hwnd: isize) -> WindowPlacementInfo {
        if hwnd == 0 {
            return WindowPlacementInfo::default();
        }
        let mut wp = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        if unsafe { GetWindowPlacement(HWND(hwnd as *mut c_void), &mut wp) }.is_err() {
            return WindowPlacementInfo::default();
        }
        WindowPlacementInfo {
            show_cmd_maximized: wp.showCmd == SW_SHOWMAXIMIZED.0 as u32,
            restore_to_maximized: (wp.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0,
            normal_width: wp.rcNormalPosition.right - wp.rcNormalPosition.left,
            normal_height: wp.rcNormalPosition.bottom - wp.rcNormalPosition.top,
        }
    }

    fn force_grant_foreground(&mut self, hwnd: isize, pid: u32) -> bool {
        force_grant_window_foreground(hwnd, pid)
    }

    fn post_syscommand_restore(&mut self, hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        unsafe {
            PostMessageW(
                Some(HWND(hwnd as *mut c_void)),
                WM_SYSCOMMAND,
                WPARAM(SC_RESTORE as usize),
                LPARAM(0),
            )
        }
        .is_ok()
    }

    fn show_window_async(&mut self, hwnd: isize, cmd: ShowWindowCmd) -> bool {
        if hwnd == 0 {
            return false;
        }
        let sw = match cmd {
            ShowWindowCmd::ShowNormal => SW_SHOWNORMAL,
            ShowWindowCmd::ShowMaximized => SW_SHOWMAXIMIZED,
        };
        unsafe { ShowWindowAsync(HWND(hwnd as *mut c_void), sw) }.as_bool()
    }

    fn set_foreground_window(&mut self, hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        unsafe { SetForegroundWindow(HWND(hwnd as *mut c_void)) }.as_bool()
    }

    fn find_visible_top_level_window_for_pids(&self, pids: &[u32]) -> Option<isize> {
        find_visible_main_window_in_pids(pids)
    }

    fn is_native_popup_menu_open(&self) -> bool {
        is_native_popup_menu_open()
    }

    fn snapshot_process_visible_popups(&self, pids: &[u32]) -> HashSet<isize> {
        snapshot_visible_popup_windows_for_pids(pids)
    }

    fn detect_hijacked_tray_menu(
        &self,
        pids: &[u32],
        tray: &TrayWakeTarget,
        baseline_popups: &HashSet<isize>,
    ) -> bool {
        if is_native_popup_menu_open() {
            return true;
        }
        let mut expanded_pids: Vec<u32> = pids.to_vec();
        if tray.raw_entry.hwnd != 0 {
            let mut owner_pid = 0u32;
            unsafe {
                let _ = GetWindowThreadProcessId(
                    HWND(tray.raw_entry.hwnd as *mut c_void),
                    Some(&mut owner_pid),
                );
            }
            if owner_pid != 0 && !expanded_pids.contains(&owner_pid) {
                expanded_pids.push(owner_pid);
            }
        }
        let after = snapshot_visible_popup_windows_for_pids(&expanded_pids);
        after.difference(baseline_popups).next().is_some()
    }

    fn cancel_tray_popup_menu(&mut self, tray: &TrayWakeTarget) {
        if tray.raw_entry.hwnd != 0 {
            let owner = HWND(tray.raw_entry.hwnd as *mut c_void);
            if unsafe { IsWindow(Some(owner)) }.as_bool() {
                unsafe {
                    let _ = PostMessageW(Some(owner), WM_CANCELMODE, WPARAM(0), LPARAM(0));
                }
            }
        }
        cancel_previous_tray_menu_owner();
    }

    fn enumerate_hidden_root_windows(&self, pids: &[u32]) -> Vec<HiddenWindowCandidate> {
        enumerate_hidden_root_windows_for_pids(pids)
    }

    fn send_tray_left_click(&mut self, tray: &TrayWakeTarget) -> bool {
        let ok = shell_win32::send_tray_wake_click(&tray.raw_entry, TrayClickKind::LeftClick)
            .unwrap_or(false);
        if ok
            && tray.is_blinking
            && let Some(rt) = self.runtime
        {
            rt.notify_tray_slot_clicked(tray.runtime_key, &tray.id);
        }
        ok
    }

    fn send_tray_double_click(&mut self, tray: &TrayWakeTarget) -> bool {
        let ok = shell_win32::send_tray_wake_click(&tray.raw_entry, TrayClickKind::DoubleClick)
            .unwrap_or(false);
        if ok
            && tray.is_blinking
            && let Some(rt) = self.runtime
        {
            rt.notify_tray_slot_clicked(tray.runtime_key, &tray.id);
        }
        ok
    }

    fn sleep(&mut self, dur: Duration) {
        thread::sleep(dur);
    }

    fn spawn_new_process(&mut self, target: &AppTargetSpec) -> Result<(), String> {
        allow_set_foreground_window_any();
        match launch_target_deelevated_with_result_sync(
            self.source,
            self.runtime.map(Arc::as_ref),
            target,
        ) {
            Ok(res) => {
                if let (Some(rt), Some(tx_id), Some(pid)) = (self.runtime, self.tx_id, res.pid) {
                    rt.attach_launch_tx_pid(tx_id, pid);
                }
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    fn activate_uwp_aumid(&mut self, aumid: &str) -> Result<(), String> {
        allow_set_foreground_window_any();
        match crate::os_services::activate_application(aumid) {
            Ok(pid) => {
                if let (Some(rt), Some(tx_id)) = (self.runtime, self.tx_id)
                    && pid != 0
                {
                    rt.attach_launch_tx_pid(tx_id, pid);
                }
                Ok(())
            }
            Err(err) => Err(err),
        }
    }
}

/// Gracefully quits or force-terminates a tray-resident background application matching `entry`
/// even when it has 0 open desktop windows (`entry.hwnds` / `entry.windows` empty).
pub fn quit_background_resident_app_async(
    runtime: Arc<ShellRuntime>,
    entry: DockAppEntry,
    force: bool,
) {
    let _ = thread::Builder::new()
        .name("shell-app-quit-resident".into())
        .spawn(move || {
            let target = AppTargetSpec::from_dock_fields(
                entry.app_id.clone(),
                entry.title.clone(),
                entry.exe_path.clone(),
                entry.launch_path.clone(),
                None,
            );
            let (session_id, procs) = snapshot_current_session_processes();
            let tray_entries = runtime.tray_entries_snapshot();
            let (_tray_opt, tray_pids) =
                resolve_matching_tray_and_pids(&target, &procs, &tray_entries);
            let pids = match_running_app_pids(&target, &procs, session_id, &tray_pids);
            if !pids.is_empty()
                && let Err(err) = quit_pids_safely(&pids, force)
            {
                shell_win32::log_warn(format!(
                    "quit_background_resident_app('{}') failed: {err}",
                    entry.title
                ));
            }
            runtime.request_tracker_refresh(false);
            runtime.request_tray_refresh();
            thread::sleep(Duration::from_millis(250));
            runtime.request_tracker_refresh(false);
            runtime.request_tray_refresh();
        });
}

struct LaunchDispatchGuard {
    cb: Option<Box<dyn FnOnce() + Send + 'static>>,
}

impl LaunchDispatchGuard {
    fn new(cb: Option<Box<dyn FnOnce() + Send + 'static>>) -> Self {
        Self { cb }
    }

    fn fire(&mut self) {
        if let Some(cb) = self.cb.take() {
            cb();
        }
    }
}

impl Drop for LaunchDispatchGuard {
    fn drop(&mut self) {
        self.fire();
    }
}

fn resolve_target_msix_aumid(
    runtime: Option<&ShellRuntime>,
    target: &AppTargetSpec,
    allow_os_lookup: bool,
) -> Option<String> {
    let candidate = crate::state::resolve_uwp_aumid(
        target.aumid.as_deref(),
        target.launch_path.as_deref(),
    )
    .or_else(|| {
        shell_win32::is_packaged_msix_aumid(&target.app_id)
            .then(|| crate::os_services::strip_aumid_prefix(&target.app_id).map(str::to_string))
            .flatten()
    });
    let pfn = candidate
        .as_deref()
        .and_then(shell_win32::extract_msix_package_family_name)
        .or_else(|| shell_win32::extract_msix_package_family_name(&target.app_id))
        .or_else(|| {
            target
                .launch_path
                .as_deref()
                .and_then(|p| shell_win32::extract_msix_package_family_name(&p.to_string_lossy()))
        })
        .or_else(|| {
            target
                .exe_path
                .as_deref()
                .and_then(|p| shell_win32::extract_msix_package_family_name(&p.to_string_lossy()))
        });
    if let Some(rt) = runtime
        && (candidate.is_some() || pfn.is_some())
    {
        let uwp_apps = rt.discovered_uwp_apps_snapshot();
        if let Some(ref cand) = candidate
            && let Some(hit) = uwp_apps.iter().find(|e| e.aumid.eq_ignore_ascii_case(cand))
        {
            return Some(hit.aumid.clone());
        }
        if let Some(ref fam) = pfn
            && let Some(hit) = uwp_apps
                .iter()
                .find(|e| e.package_family_name.eq_ignore_ascii_case(fam))
        {
            return Some(hit.aumid.clone());
        }
    }
    if allow_os_lookup
        && let Some(ref fam) = pfn
        && let Some(resolved) =
            crate::os_services::resolve_uwp_aumid_for_package_family(fam, candidate.as_deref())
    {
        return Some(resolved);
    }
    candidate
}

fn activate_aumid_with_shell_folder_fallback(
    source: &'static str,
    aumid: &str,
    fallback_path: Option<PathBuf>,
) -> Result<LaunchResult, String> {
    match crate::os_services::activate_application(aumid) {
        Ok(pid) => Ok(LaunchResult {
            pid: (pid != 0).then_some(pid),
        }),
        Err(err) => {
            let fb = fallback_path
                .unwrap_or_else(|| PathBuf::from(format!(r"shell:AppsFolder\{aumid}")));
            let fb_res = launch_shell_path_deelevated_with_result_and_url_fallback(&fb);
            if let Err(ref fb_err) = fb_res {
                let msg = format!(
                    "{source} activate_application('{aumid}') & fallback '{}' failed: {err}; {fb_err}",
                    fb.display()
                );
                shell_win32::log_warn(&msg);
                eprintln!("[shell-app] {msg}");
            }
            fb_res
        }
    }
}

fn launch_target_deelevated_with_result_sync(
    source: &'static str,
    runtime: Option<&ShellRuntime>,
    target: &AppTargetSpec,
) -> Result<LaunchResult, String> {
    let path_exists = target.launch_path.as_deref().is_some_and(|p| {
        !crate::state::is_virtual_uwp_launch_path(p) && p.exists()
    });
    let effective_aumid = resolve_target_msix_aumid(runtime, target, true);
    match crate::state::decide_app_launch_plan(
        target.launch_path.as_deref(),
        effective_aumid.as_deref(),
        path_exists,
    ) {
        crate::state::AppLaunchPlan::ShellPathThenAumid {
            path,
            fallback_aumid,
        } => match launch_shell_path_deelevated_with_result_and_url_fallback(&path) {
            Ok(res) => Ok(res),
            Err(err) => {
                let msg = format!("{source} shell launch '{}' failed: {err}", path.display());
                shell_win32::log_warn(&msg);
                eprintln!("[shell-app] {msg}");
                if let Some(aumid) =
                    fallback_aumid.or_else(|| resolve_target_msix_aumid(runtime, target, true))
                {
                    activate_aumid_with_shell_folder_fallback(source, &aumid, None)
                } else {
                    Err(err)
                }
            }
        },
        crate::state::AppLaunchPlan::AumidThenShellFolder {
            aumid,
            fallback_path,
        } => activate_aumid_with_shell_folder_fallback(source, &aumid, fallback_path),
        crate::state::AppLaunchPlan::Unlaunchable => {
            if let Some(ref exe) = target.exe_path {
                if shell_win32::is_protected_windows_apps_package_path(exe)
                    && let Some(aumid) = effective_aumid
                {
                    activate_aumid_with_shell_folder_fallback(source, &aumid, None)
                } else {
                    launch_shell_path_deelevated_with_result_and_url_fallback(exe)
                }
            } else {
                Err(format!("{source} cannot launch '{}': missing target", target.title))
            }
        }
    }
}

fn launch_shell_path_deelevated_with_result_and_url_fallback(
    path: &Path,
) -> Result<LaunchResult, String> {
    match launch_path_deelevated_with_result(path) {
        Ok(res) => Ok(res),
        Err(err) => {
            let is_url = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("url"));
            if is_url
                && let Some(uri) = shell_win32::icons::parse_url_shortcut_fields(path).url
            {
                return open_settings_uri(&uri)
                    .map(|()| LaunchResult { pid: None })
                    .map_err(|uri_err| format!("{err}; .url fallback '{uri}' failed: {uri_err}"));
            }
            Err(err.to_string())
        }
    }
}

fn try_activate_stage0_window_from_runtime(
    runtime: &ShellRuntime,
    target: &AppTargetSpec,
    on_launch_dispatched: &mut Option<Box<dyn FnOnce() + Send + 'static>>,
) -> bool {
    let entries = runtime
        .dock_entries
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let target_keys = target_lookup_keys(target);
    let Some(entry) = entries.iter().find(|e| {
        let e_id = e.app_id.trim().to_ascii_lowercase();
        let e_exe = e.exe_path.as_deref().map(normalize_path_key);
        target_keys
            .iter()
            .any(|k| k == &e_id || e_exe.as_ref().is_some_and(|ex| ex == k))
    }) else {
        return false;
    };

    if !entry.is_running || entry.windows.is_empty() {
        return false;
    }

    let hwnd_to_focus = entry
        .windows
        .iter()
        .find(|w| !w.is_minimized)
        .or_else(|| entry.windows.first())
        .map(|w| w.hwnd)
        .filter(|&h| h != 0);
    let Some(hwnd) = hwnd_to_focus else {
        return false;
    };

    let fallback_path = entry.launch_path.clone().or_else(|| entry.exe_path.clone());
    let mut dispatch_guard = LaunchDispatchGuard::new(on_launch_dispatched.take());
    let spawn_res = thread::Builder::new()
        .name("shell-app-stage0-activate".into())
        .spawn(move || {
            allow_set_foreground_window_any();
            let _ = shell_win32::restore_or_reopen_hwnd(hwnd, fallback_path.as_deref());
            dispatch_guard.fire();
        });
    if spawn_res.is_err() {
        // Guard drops on caller thread if spawn failed (already moved into closure if Ok).
    }
    true
}

/// Unified asynchronous activation & single-instance reuse entrypoint for Dock, Apps Launcher,
/// and Spotlight.
///
/// - Grants foreground activation permission synchronously and registers a first-class
///   [`crate::os_services::LaunchTransactionManager`] transaction.
/// - Checks Stage 0 (`dock_entries` already holds visible/minimized windows) when
///   `!force_new_instance`.
/// - Dispatches Stage 1 (existing process wake) or cold launch off the UI thread on an STA worker.
/// - Invokes `on_cold_launch` **only** when a cold process launch actually proceeds (never when
///   waking a background process or when debounced by [`PendingLaunchGuard`]).
pub fn activate_or_launch_from_runtime(
    source: &'static str,
    runtime: Arc<ShellRuntime>,
    target: AppTargetSpec,
    force_new_instance: bool,
    on_cold_launch: Option<Box<dyn FnOnce() + Send + 'static>>,
) {
    activate_or_launch_from_runtime_with_tx(
        source,
        runtime,
        target,
        force_new_instance,
        None,
        on_cold_launch,
        None,
    );
}

/// Full-featured variant of [`activate_or_launch_from_runtime`] accepting an optional
/// pre-registered launch transaction ID and an `on_launch_dispatched` hook fired **after**
/// `AllowSetForegroundWindow` + `ShellExecuteExW`/`ActivateApplication`/Stage-0 focus dispatch
/// completes (allowing Apps Launcher and Spotlight overlays to dismiss without prematurely
/// surrendering Windows' foreground lock).
pub fn activate_or_launch_from_runtime_with_tx(
    source: &'static str,
    runtime: Arc<ShellRuntime>,
    target: AppTargetSpec,
    force_new_instance: bool,
    pre_registered_tx_id: Option<u64>,
    on_cold_launch: Option<Box<dyn FnOnce() + Send + 'static>>,
    mut on_launch_dispatched: Option<Box<dyn FnOnce() + Send + 'static>>,
) {
    allow_set_foreground_window_any();

    if force_new_instance {
        if let Some(cb) = on_cold_launch {
            cb();
        }
        let tx_id =
            pre_registered_tx_id.unwrap_or_else(|| runtime.begin_launch_transaction(&target));
        launch_new_instance_from_runtime(
            source,
            runtime,
            target,
            Some(tx_id),
            on_launch_dispatched,
        );
        return;
    }

    if try_activate_stage0_window_from_runtime(&runtime, &target, &mut on_launch_dispatched) {
        if let Some(tx_id) = pre_registered_tx_id {
            runtime.cancel_launch_tx(tx_id);
        }
        return;
    }

    let tx_id = pre_registered_tx_id.unwrap_or_else(|| runtime.begin_launch_transaction(&target));
    let mut dispatch_guard = LaunchDispatchGuard::new(on_launch_dispatched);
    let rt_worker = Arc::clone(&runtime);
    let spawn_res = thread::Builder::new()
        .name("shell-app-activate".into())
        .spawn(move || {
            let now = Instant::now();
            let enriched = AppTargetSpec::from_dock_fields(
                target.app_id.clone(),
                target.title.clone(),
                target.exe_path.clone(),
                target.launch_path.clone(),
                target.aumid.clone(),
            );
            rt_worker.merge_launch_tx_target_keys(tx_id, &enriched);
            let keys = target_lookup_keys(&enriched);
            let exemption = classify_app_exemption(&enriched);

            let (matching_pids, matching_tray) = match exemption {
                AppExemption::None => {
                    let (session_id, procs) = snapshot_current_session_processes();
                    let tray_entries = rt_worker.tray_entries_snapshot();
                    let (tray_opt, tray_pids) =
                        resolve_matching_tray_and_pids(&enriched, &procs, &tray_entries);
                    let pids = match_running_app_pids(&enriched, &procs, session_id, &tray_pids);
                    (pids, tray_opt)
                }
                _ => (Vec::new(), None),
            };

            let cached_main = rt_worker.lookup_last_known_main_window(&keys);
            if let Some(rec) = cached_main
                && !unsafe { IsWindow(Some(HWND(rec.hwnd as *mut c_void))) }.as_bool()
            {
                rt_worker.invalidate_last_known_main_window(rec.hwnd);
            }

            let is_cold_or_fallback = match &exemption {
                AppExemption::Explorer
                | AppExemption::TerminalShell
                | AppExemption::MultiWindowBrowser => true,
                AppExemption::UwpPackaged { .. } => false,
                AppExemption::None => matching_pids.is_empty(),
            };
            if is_cold_or_fallback && !rt_worker.try_acquire_pending_launch(&keys, now) {
                rt_worker.cancel_launch_tx(tx_id);
                dispatch_guard.fire();
                return;
            }
            if is_cold_or_fallback && let Some(cb) = on_cold_launch {
                cb();
            }

            let mut backend = Win32AppActivationBackend {
                runtime: Some(&rt_worker),
                source,
                tx_id: Some(tx_id),
            };
            let outcome = match (&exemption, matching_pids.is_empty()) {
                (
                    AppExemption::Explorer
                    | AppExemption::TerminalShell
                    | AppExemption::MultiWindowBrowser,
                    _,
                )
                | (AppExemption::None, true) => {
                    // Direct cold launch using runtime-acquired debounce slot.
                    if backend.spawn_new_process(&enriched).is_err() {
                        rt_worker.cancel_launch_tx(tx_id);
                    }
                    ActivationOutcome::ColdLaunchedNewProcess
                }
                _ => {
                    // Snapshot active debounce & hijacked-tray keys without holding locks across Win32 calls.
                    let mut local_guard = rt_worker.snapshot_pending_launch_for_keys(&keys, now);
                    let mut hijacked = rt_worker.snapshot_tray_single_click_hijacked();
                    let hijacked_before_len = hijacked.len();
                    let out = execute_activate_or_launch(
                        &enriched,
                        false,
                        now,
                        cached_main,
                        &matching_pids,
                        matching_tray.as_ref(),
                        &mut local_guard,
                        &mut hijacked,
                        &mut backend,
                    );
                    if hijacked.len() > hijacked_before_len {
                        let new_keys: Vec<String> = hijacked.into_iter().collect();
                        rt_worker.mark_tray_single_click_hijacked(&new_keys);
                    }
                    if matches!(out, ActivationOutcome::FallbackLaunchedIpcSingleInstance) {
                        let _ = rt_worker.try_acquire_pending_launch(&keys, now);
                    }
                    out
                }
            };
            let keep_tx_active = matches!(
                outcome,
                ActivationOutcome::ColdLaunchedNewProcess
                    | ActivationOutcome::ActivatedUwpApplication
                    | ActivationOutcome::FallbackLaunchedIpcSingleInstance
                    | ActivationOutcome::LaunchedNewInstanceForced
            );
            if !keep_tx_active {
                rt_worker.cancel_launch_tx(tx_id);
            }
            dispatch_guard.fire();
            shell_win32::log_info(format!(
                "app_activator[{source}] app='{}' tx={tx_id} pids={matching_pids:?} outcome={outcome:?}",
                enriched.app_id
            ));
        });

    if let Err(err) = spawn_res {
        runtime.cancel_launch_tx(tx_id);
        let msg = format!("{source} spawn shell-app-activate failed: {err}");
        shell_win32::log_warn(&msg);
        eprintln!("[shell-app] {msg}");
    }
}

/// Launches a fresh instance / new window directly (used by `Shift + Click` and `"打开新窗口"`).
///
/// Bypasses single-instance reuse and [`PendingLaunchGuard`], while respecting UWP AUMID
/// activation and Explorer COM de-elevation when elevated.
pub fn launch_new_instance_async(source: &'static str, target: AppTargetSpec) {
    launch_new_instance_inner(source, None, target, None, None);
}

/// Runtime-connected variant of [`launch_new_instance_async`] that binds a launch transaction,
/// attaches the returned child/UWP PID, and invokes `on_launch_dispatched` right after launch
/// dispatch completes.
pub fn launch_new_instance_from_runtime(
    source: &'static str,
    runtime: Arc<ShellRuntime>,
    target: AppTargetSpec,
    pre_registered_tx_id: Option<u64>,
    on_launch_dispatched: Option<Box<dyn FnOnce() + Send + 'static>>,
) {
    let tx_id = pre_registered_tx_id.unwrap_or_else(|| runtime.begin_launch_transaction(&target));
    launch_new_instance_inner(
        source,
        Some(runtime),
        target,
        Some(tx_id),
        on_launch_dispatched,
    );
}

fn launch_new_instance_inner(
    source: &'static str,
    runtime: Option<Arc<ShellRuntime>>,
    target: AppTargetSpec,
    tx_id: Option<u64>,
    on_launch_dispatched: Option<Box<dyn FnOnce() + Send + 'static>>,
) {
    allow_set_foreground_window_any();
    let path_exists = target.launch_path.as_deref().is_some_and(|p| {
        !crate::state::is_virtual_uwp_launch_path(p) && p.exists()
    });
    let resolved_aumid = resolve_target_msix_aumid(runtime.as_deref(), &target, false);
    match crate::state::decide_app_launch_plan(
        target.launch_path.as_deref(),
        resolved_aumid.as_deref(),
        path_exists,
    ) {
        crate::state::AppLaunchPlan::AumidThenShellFolder {
            aumid,
            fallback_path,
        } => {
            let aumid_log = aumid.clone();
            let mut dispatch_guard = LaunchDispatchGuard::new(on_launch_dispatched);
            crate::os_services::activate_application_async(
                aumid.clone(),
                Some(Box::new(move |res| match res {
                    Ok(pid) => {
                        if let (Some(rt), Some(id)) = (runtime.as_ref(), tx_id)
                            && pid != 0
                        {
                            rt.attach_launch_tx_pid(id, pid);
                        }
                        dispatch_guard.fire();
                    }
                    Err(err) => {
                        let msg = format!(
                            "{source} activate_application('{aumid_log}') failed: {err}"
                        );
                        shell_win32::log_warn(&msg);
                        eprintln!("[shell-app] {msg}");
                        let fb = fallback_path
                            .unwrap_or_else(|| PathBuf::from(format!(r"shell:AppsFolder\{aumid}")));
                        let _ = thread::Builder::new()
                            .name("shell-app-new-instance".into())
                            .spawn(move || {
                                allow_set_foreground_window_any();
                                match launch_shell_path_deelevated_with_result_and_url_fallback(&fb)
                                {
                                    Ok(lr) => {
                                        if let (Some(rt), Some(id), Some(pid)) =
                                            (runtime.as_ref(), tx_id, lr.pid)
                                        {
                                            rt.attach_launch_tx_pid(id, pid);
                                        }
                                    }
                                    Err(_) => {
                                        if let (Some(rt), Some(id)) = (runtime.as_ref(), tx_id) {
                                            rt.cancel_launch_tx(id);
                                        }
                                    }
                                }
                                dispatch_guard.fire();
                            });
                    }
                })),
            );
        }
        _ => {
            let mut dispatch_guard = LaunchDispatchGuard::new(on_launch_dispatched);
            let rt_err = runtime.clone();
            let spawn_res = thread::Builder::new()
                .name("shell-app-new-instance".into())
                .spawn(move || {
                    let enriched = AppTargetSpec::from_dock_fields(
                        target.app_id.clone(),
                        target.title.clone(),
                        target.exe_path.clone(),
                        target.launch_path.clone(),
                        target.aumid.clone(),
                    );
                    if let (Some(rt), Some(id)) = (runtime.as_ref(), tx_id) {
                        rt.merge_launch_tx_target_keys(id, &enriched);
                    }
                    allow_set_foreground_window_any();
                    match launch_target_deelevated_with_result_sync(
                        source,
                        runtime.as_deref(),
                        &enriched,
                    ) {
                        Ok(res) => {
                            if let (Some(rt), Some(id), Some(pid)) =
                                (runtime.as_ref(), tx_id, res.pid)
                            {
                                rt.attach_launch_tx_pid(id, pid);
                            }
                        }
                        Err(err) => {
                            if let (Some(rt), Some(id)) = (runtime.as_ref(), tx_id) {
                                rt.cancel_launch_tx(id);
                            }
                            let msg = format!("{source} new instance failed: {err}");
                            shell_win32::log_warn(&msg);
                            eprintln!("[shell-app] {msg}");
                        }
                    }
                    dispatch_guard.fire();
                });
            if let Err(err) = spawn_res {
                if let (Some(rt), Some(id)) = (rt_err.as_ref(), tx_id) {
                    rt.cancel_launch_tx(id);
                }
                let msg = format!("{source} spawn shell-app-new-instance failed: {err}");
                shell_win32::log_warn(&msg);
                eprintln!("[shell-app] {msg}");
            }
        }
    }
}
