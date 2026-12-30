//! Same-session OS process snapshot, multi-process exe matching, and tray-icon owner correlation.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

use crate::os_services::raii_handles::OwnedKernelHandle;
use shell_win32::TrayIconEntry;
use shell_win32::raii::enumerate_wts_processes;
use shell_win32::{
    canonical_app_family_stem, extract_app_install_dirs, extract_msix_package_family_name,
    normalize_path_key, query_hwnd_exe_path_cached, query_process_exe_path_cached,
};

use super::identity::{AppExemption, AppTargetSpec, classify_app_exemption, leaf_file_name_lower};
use super::window_filter::TrayWakeTarget;

/// Snapshot row for one live process inside the OS process table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRecord {
    pub pid: u32,
    pub ppid: u32,
    pub session_id: u32,
    pub exe_name: String,
    pub exe_path: Option<PathBuf>,
}

/// Captures `(current_session_id, processes_in_current_session)` via `CreateToolhelp32Snapshot`,
/// `ProcessIdToSessionId`, and [`query_process_exe_path_cached`].
pub fn snapshot_current_session_processes() -> (u32, Vec<ProcessRecord>) {
    let cur_pid = unsafe { GetCurrentProcessId() };
    let mut cur_session = 0u32;
    if unsafe { ProcessIdToSessionId(cur_pid, &mut cur_session) }.is_err() {
        if let Some(wts) = enumerate_wts_processes()
            && let Some(me) = wts.iter().find(|e| e.pid == cur_pid)
        {
            cur_session = me.session_id;
        } else {
            return (0, Vec::new());
        }
    }

    let raw_snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) => h,
        Err(_) => return (cur_session, Vec::new()),
    };
    let Some(snap) = OwnedKernelHandle::from_valid(raw_snap) else {
        return (cur_session, Vec::new());
    };

    let mut wts_sessions: Option<HashMap<u32, u32>> = None;
    let mut resolve_session = |pid: u32| -> Option<u32> {
        let mut sid = 0u32;
        if unsafe { ProcessIdToSessionId(pid, &mut sid) }.is_ok() {
            return Some(sid);
        }
        let map = wts_sessions.get_or_insert_with(|| {
            enumerate_wts_processes()
                .unwrap_or_default()
                .into_iter()
                .map(|e| (e.pid, e.session_id))
                .collect()
        });
        map.get(&pid).copied()
    };

    let mut records = Vec::new();
    let mut pe = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap.raw(), &mut pe) }.is_ok() {
        loop {
            let pid = pe.th32ProcessID;
            if pid != 0 && pid != cur_pid && resolve_session(pid) == Some(cur_session) {
                let exe_name = utf16_array_to_string(&pe.szExeFile);
                let exe_path = query_limited_process_image_path(pid);
                records.push(ProcessRecord {
                    pid,
                    ppid: pe.th32ParentProcessID,
                    session_id: cur_session,
                    exe_name,
                    exe_path,
                });
            }
            pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if unsafe { Process32NextW(snap.raw(), &mut pe) }.is_err() {
                break;
            }
        }
    }

    (cur_session, records)
}

fn utf16_array_to_string(buf: &[u16]) -> String {
    let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..nul])
}

fn query_limited_process_image_path(pid: u32) -> Option<PathBuf> {
    query_process_exe_path_cached(pid)
}

/// Returns `true` if `exe_file_name_lower` is an uninstaller, crashpad, updater, or helper daemon
/// that must never be mistaken for the user's primary application executable.
pub fn is_excluded_auxiliary_exe(exe_file_name_lower: &str, expected_target_leaf: Option<&str>) -> bool {
    let leaf = exe_file_name_lower.trim().to_ascii_lowercase();
    if leaf.is_empty() {
        return true;
    }
    if expected_target_leaf.is_some_and(|exp| exe_leaf_alias_matches(&leaf, exp)) {
        return false;
    }
    leaf.starts_with("uninstall")
        || leaf.starts_with("unins")
        || leaf.starts_with("setup")
        || leaf.starts_with("installer")
        || leaf.starts_with("crashreporter")
        || leaf.starts_with("elevate")
        || leaf.starts_with("wmpf")
        || leaf.ends_with("updater.exe")
        || leaf.ends_with("update.exe")
        || matches!(
            leaf.as_str(),
            "crashpad_handler.exe"
                | "crashhandler.exe"
                | "updater.exe"
                | "update.exe"
                | "squirrel.exe"
                | "elevation_service.exe"
                | "notification_helper.exe"
                | "chrmstp.exe"
                | "weixinext.exe"
                | "weixinupdate.exe"
                | "weixinappex.exe"
                | "wechatappex.exe"
                | "wechatweb.exe"
                | "wechatocr.exe"
                | "wechatplayer.exe"
                | "wechatutility.exe"
                | "qqappex.exe"
        )
}

#[inline]
fn exe_leaf_alias_matches(candidate_leaf: &str, target_leaf: &str) -> bool {
    candidate_leaf == target_leaf
        || matches!(
            (candidate_leaf, target_leaf),
            ("weixin.exe", "wechat.exe")
                | ("wechat.exe", "weixin.exe")
                | ("qqsclauncher.exe", "qq.exe")
                | ("qq.exe", "qqsclauncher.exe")
        )
}

fn resolve_tray_entry_exe_path(entry: &TrayIconEntry) -> PathBuf {
    let resolved = shell_win32::resolve_notify_icon_exe_path(&entry.exe_name);
    if !resolved.as_os_str().is_empty() {
        return resolved;
    }
    if !entry.exe_name.trim().is_empty() {
        return PathBuf::from(&entry.exe_name);
    }
    if entry.hwnd != 0
        && let Some(path) = query_hwnd_exe_path_cached(entry.hwnd)
    {
        return path;
    }
    PathBuf::new()
}

fn collect_target_exe_candidates(target: &AppTargetSpec) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut push_unique = |p: PathBuf| {
        let norm = normalize_path_key(&p);
        if !norm.is_empty() && !paths.iter().any(|existing: &PathBuf| normalize_path_key(existing) == norm) {
            paths.push(p);
        }
    };
    if let Some(ref exe) = target.exe_path {
        push_unique(exe.clone());
    }
    if let Some(ref lp) = target.launch_path
        && lp
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        push_unique(lp.clone());
    }
    paths
}

/// Pure, deterministic process matcher implementing Module 1:
/// - Session isolation (`proc.session_id == current_session_id`),
/// - Exact normalized `target_exe_path` matching (ignoring case & `\\?\`),
/// - Squirrel `Update.exe --processStart <App.exe>` and dedicated install-root penetration
///   (excluding uninstaller / crashpad / updater helpers),
/// - Root parent PID & active tray-owner PID priority sorting.
pub fn match_running_app_pids(
    target: &AppTargetSpec,
    processes: &[ProcessRecord],
    current_session_id: u32,
    tray_pids: &HashSet<u32>,
) -> Vec<u32> {
    if !matches!(classify_app_exemption(target), AppExemption::None) {
        return Vec::new();
    }
    // Chromium/Edge multi-profile shortcuts must stay isolated per profile rather than stealing an
    // unrelated profile's background browser process.
    if target.profile_directory.is_some() || target.app_id.contains("::profile=") {
        return Vec::new();
    }

    let target_paths = collect_target_exe_candidates(target);
    if target_paths.is_empty() {
        return Vec::new();
    }

    let expected_squirrel_leaf = target
        .squirrel_process_start
        .as_deref()
        .map(|s| {
            s.trim()
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or(s)
                .trim()
                .to_ascii_lowercase()
        })
        .filter(|s| !s.is_empty());

    let norm_targets: Vec<(String, Option<String>)> = target_paths
        .iter()
        .map(|p| {
            let norm = normalize_path_key(p);
            let leaf = Path::new(&norm)
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string);
            (norm, leaf)
        })
        .collect();

    let is_squirrel_wrapper = norm_targets
        .iter()
        .any(|(_, leaf)| leaf.as_deref() == Some("update.exe"));

    let install_dirs: Vec<String> = if is_squirrel_wrapper {
        Vec::new()
    } else {
        target_paths
            .iter()
            .flat_map(|p| extract_app_install_dirs(&normalize_path_key(p)))
            .collect()
    };

    let primary_leaf = expected_squirrel_leaf
        .clone()
        .or_else(|| norm_targets.iter().find_map(|(_, l)| l.clone()));

    let mut matched: Vec<&ProcessRecord> = Vec::new();
    for proc in processes {
        if proc.pid == 0 || proc.session_id != current_session_id {
            continue;
        }
        let proc_leaf = proc
            .exe_path
            .as_deref()
            .and_then(leaf_file_name_lower)
            .unwrap_or_else(|| proc.exe_name.trim().to_ascii_lowercase());
        if proc_leaf.is_empty() || is_excluded_auxiliary_exe(&proc_leaf, primary_leaf.as_deref()) {
            continue;
        }

        let is_match = if let Some(ref proc_exe) = proc.exe_path {
            let proc_norm = normalize_path_key(proc_exe);
            let exact_hit = norm_targets.iter().any(|(t_norm, _)| *t_norm == proc_norm);
            let squirrel_hit = !exact_hit
                && target_paths.iter().any(|pin_exe| {
                    shell_win32::squirrel_stub_matches(
                        pin_exe,
                        target.squirrel_process_start.as_deref(),
                        proc_exe,
                    )
                });
            let install_dir_hit = !exact_hit
                && !squirrel_hit
                && !install_dirs.is_empty()
                && install_dirs.iter().any(|dir| {
                    proc_norm.len() > dir.len()
                        && proc_norm.starts_with(dir.as_str())
                        && matches!(proc_norm.as_bytes().get(dir.len()).copied(), Some(b'\\' | b'/'))
                });
            let alias_hit = !exact_hit
                && !squirrel_hit
                && !install_dir_hit
                && primary_leaf
                    .as_deref()
                    .is_some_and(|exp| exp != "update.exe" && exe_leaf_alias_matches(&proc_leaf, exp));
            exact_hit || squirrel_hit || install_dir_hit || alias_hit
        } else {
            // Elevated target process within the same desktop session where QueryFullProcessImageNameW
            // was inaccessible: fall back strictly to exact/alias leaf executable name match.
            primary_leaf
                .as_deref()
                .is_some_and(|exp| exe_leaf_alias_matches(&proc_leaf, exp) && exp != "update.exe")
        };

        if is_match {
            matched.push(proc);
        }
    }

    if matched.is_empty() {
        return Vec::new();
    }

    let matched_pids: HashSet<u32> = matched.iter().map(|p| p.pid).collect();
    matched.sort_by_key(|p| {
        let is_root = !matched_pids.contains(&p.ppid);
        let has_tray = tray_pids.contains(&p.pid);
        (
            !(is_root && has_tray),
            !is_root,
            !has_tray,
            p.pid,
        )
    });

    let mut out = Vec::with_capacity(matched.len());
    for p in matched {
        if !out.contains(&p.pid) {
            out.push(p.pid);
        }
    }
    out
}

pub(super) fn resolve_matching_tray_and_pids(
    target: &AppTargetSpec,
    processes: &[ProcessRecord],
    tray_entries: &[TrayIconEntry],
) -> (Option<TrayWakeTarget>, HashSet<u32>) {
    let target_paths = collect_target_exe_candidates(target);
    let target_norm_paths: Vec<String> = target_paths.iter().map(|p| normalize_path_key(p)).collect();
    let target_leaves: Vec<String> = target_paths
        .iter()
        .filter_map(|p| leaf_file_name_lower(p))
        .collect();
    let squirrel_leaf = target
        .squirrel_process_start
        .as_deref()
        .and_then(|s| s.trim().rsplit(['\\', '/']).next())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let proc_by_pid: HashMap<u32, &ProcessRecord> = processes.iter().map(|p| (p.pid, p)).collect();
    let mut tray_pids = HashSet::new();
    let mut best_tray: Option<((bool, bool, bool), TrayWakeTarget)> = None;

    for entry in tray_entries {
        let mut owner_pid = 0u32;
        let mut hwnd_is_live = false;
        if entry.hwnd != 0 {
            let h = HWND(entry.hwnd as *mut c_void);
            if unsafe { IsWindow(Some(h)) }.as_bool() {
                hwnd_is_live = true;
                unsafe {
                    let _ = GetWindowThreadProcessId(h, Some(&mut owner_pid));
                }
            }
        }
        if !entry.is_visible && !hwnd_is_live {
            continue;
        }

        let tray_path = resolve_tray_entry_exe_path(entry);
        let tray_norm = normalize_path_key(&tray_path);
        let tray_leaf = Path::new(&tray_norm)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !tray_leaf.is_empty()
            && is_excluded_auxiliary_exe(
                &tray_leaf,
                target_leaves.first().map(String::as_str),
            )
        {
            continue;
        }

        // Check owner PID's process path (when alive in our session) or tray exe_name match.
        let pid_matches_target = owner_pid != 0
            && proc_by_pid.get(&owner_pid).is_some_and(|p| {
                let p_leaf = p
                    .exe_path
                    .as_deref()
                    .and_then(leaf_file_name_lower)
                    .unwrap_or_else(|| p.exe_name.to_ascii_lowercase());
                let exact_or_sq = p.exe_path.as_deref().is_some_and(|ep| {
                    let ep_norm = normalize_path_key(ep);
                    target_norm_paths.contains(&ep_norm)
                        || target_paths.iter().any(|pin_exe| {
                            shell_win32::squirrel_stub_matches(
                                pin_exe,
                                target.squirrel_process_start.as_deref(),
                                ep,
                            )
                        })
                });
                exact_or_sq
                    || squirrel_leaf
                        .as_deref()
                        .is_some_and(|sl| exe_leaf_alias_matches(&p_leaf, sl))
                    || target_leaves
                        .iter()
                        .any(|tl| exe_leaf_alias_matches(&p_leaf, tl))
            });

        let exe_matches_target = !tray_norm.is_empty()
            && (target_norm_paths.contains(&tray_norm)
                || target_paths.iter().any(|pin_exe| {
                    shell_win32::squirrel_stub_matches(
                        pin_exe,
                        target.squirrel_process_start.as_deref(),
                        Path::new(&tray_norm),
                    )
                })
                || (!tray_leaf.is_empty()
                    && (squirrel_leaf
                        .as_deref()
                        .is_some_and(|sl| exe_leaf_alias_matches(&tray_leaf, sl))
                        || target_leaves
                            .iter()
                            .any(|tl| tl != "update.exe" && exe_leaf_alias_matches(&tray_leaf, tl)))));

        if pid_matches_target || exe_matches_target {
            if owner_pid != 0 {
                tray_pids.insert(owner_pid);
            } else if !tray_leaf.is_empty() {
                for p in processes {
                    let p_leaf = p
                        .exe_path
                        .as_deref()
                        .and_then(leaf_file_name_lower)
                        .unwrap_or_else(|| p.exe_name.to_ascii_lowercase());
                    if exe_leaf_alias_matches(&p_leaf, &tray_leaf) {
                        tray_pids.insert(p.pid);
                    }
                }
            }
            let cand = TrayWakeTarget {
                id: entry.id.clone(),
                runtime_key: entry.runtime_key(),
                exe_name: entry.exe_name.clone(),
                is_blinking: entry.is_blinking,
                raw_entry: entry.clone(),
            };
            let rank = (cand.is_blinking, entry.is_visible, hwnd_is_live);
            if best_tray
                .as_ref()
                .is_none_or(|(best_rank, _)| rank > *best_rank)
            {
                best_tray = Some((rank, cand));
            }
        }
    }

    (best_tray.map(|(_, t)| t), tray_pids)
}

/// Returns `true` when `target` corresponds to any visible live system tray icon in `tray_entries`
/// (excluding Explorer, raw `ApplicationFrameHost`, terminals, browsers, and multi-profile Chrome
/// entries) so Dock can keep its soft background-resident indicator lit when 0 desktop windows are
/// open (for both pinned and recent slots, including `QQScLauncher.exe` aliases and packaged
/// Store/MSIX apps).
pub fn entry_matches_live_tray_icon(
    target: &AppTargetSpec,
    tray_entries: &[TrayIconEntry],
) -> bool {
    let is_uwp_packaged = match classify_app_exemption(target) {
        AppExemption::None => false,
        AppExemption::UwpPackaged { aumid } if !aumid.is_empty() => true,
        _ => return false,
    };
    if target.profile_directory.is_some()
        || target.app_id.contains("::profile=")
        || tray_entries.is_empty()
    {
        return false;
    }

    let target_paths = collect_target_exe_candidates(target);
    let target_norm_paths: Vec<String> = target_paths.iter().map(|p| normalize_path_key(p)).collect();
    let target_leaves: Vec<String> = target_paths
        .iter()
        .filter_map(|p| leaf_file_name_lower(p))
        .collect();
    let target_pfn = target
        .aumid
        .as_deref()
        .and_then(extract_msix_package_family_name)
        .or_else(|| extract_msix_package_family_name(&target.app_id))
        .or_else(|| {
            target_norm_paths
                .iter()
                .find_map(|p| extract_msix_package_family_name(p))
        });
    let target_family = if is_uwp_packaged && target_paths.is_empty() {
        canonical_app_family_stem(
            target.exe_path.as_deref().or(target.launch_path.as_deref()),
            target.aumid.as_deref().or(Some(target.app_id.as_str())),
            None,
            None,
        )
    } else {
        None
    };
    let squirrel_leaf = target
        .squirrel_process_start
        .as_deref()
        .and_then(|s| s.trim().rsplit(['\\', '/']).next())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let is_squirrel_wrapper = target_leaves.iter().any(|l| l == "update.exe");
    let install_dirs: Vec<String> = if is_squirrel_wrapper {
        Vec::new()
    } else {
        target_paths
            .iter()
            .flat_map(|p| extract_app_install_dirs(&normalize_path_key(p)))
            .collect()
    };

    for entry in tray_entries {
        if !entry.is_visible {
            continue;
        }
        let tray_path = resolve_tray_entry_exe_path(entry);
        let tray_norm = normalize_path_key(&tray_path);
        let tray_leaf = Path::new(&tray_norm)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if tray_leaf.is_empty() || is_excluded_auxiliary_exe(&tray_leaf, squirrel_leaf.as_deref()) {
            continue;
        }

        let exact_hit = target_norm_paths.contains(&tray_norm);
        let squirrel_hit = target_paths.iter().any(|pin_exe| {
            shell_win32::squirrel_stub_matches(
                pin_exe,
                target.squirrel_process_start.as_deref(),
                &tray_path,
            )
        });
        let dir_hit = !install_dirs.is_empty()
            && install_dirs.iter().any(|dir| {
                tray_norm.len() > dir.len()
                    && tray_norm.starts_with(dir.as_str())
                    && matches!(tray_norm.as_bytes().get(dir.len()).copied(), Some(b'\\' | b'/'))
            });
        let leaf_hit = squirrel_leaf
            .as_deref()
            .is_some_and(|sl| exe_leaf_alias_matches(&tray_leaf, sl))
            || target_leaves
                .iter()
                .any(|tl| tl != "update.exe" && exe_leaf_alias_matches(&tray_leaf, tl));
        let pfn_hit = target_pfn.is_some()
            && target_pfn == extract_msix_package_family_name(&tray_norm);
        let uwp_family_hit = target_family.is_some()
            && target_family == canonical_app_family_stem(Some(&tray_path), None, None, None);

        if exact_hit || squirrel_hit || dir_hit || leaf_hit || pfn_hit || uwp_family_hit {
            return true;
        }
    }

    false
}
