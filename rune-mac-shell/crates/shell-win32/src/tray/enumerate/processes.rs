use std::collections::HashMap;
use std::mem::size_of;
use std::path::Path;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::GetCurrentProcessId;

use crate::raii::OwnedHandle;
use crate::utf16_slice_to_string;
use crate::window_tracker::normalize_path_key;

pub(in crate::tray) struct RunningProcessMap {
    pub(in crate::tray) by_full_path: HashMap<String, Vec<u32>>,
    pub(in crate::tray) by_file_name: HashMap<String, Vec<u32>>,
}

impl RunningProcessMap {
    pub(in crate::tray) fn find_pids(&self, resolved_exe: &Path) -> Vec<u32> {
        let norm = normalize_path_key(resolved_exe);
        if !norm.is_empty()
            && let Some(pids) = self.by_full_path.get(&norm)
            && !pids.is_empty()
        {
            return pids.clone();
        }
        if let Some(fname) = resolved_exe.file_name().and_then(|s| s.to_str()) {
            let lower = fname.to_ascii_lowercase();
            if let Some(pids) = self.by_file_name.get(&lower) {
                return pids.clone();
            }
        }
        Vec::new()
    }
}

#[inline]
pub(in crate::tray) fn process_matches_desktop_session(
    expected_session: Option<u32>,
    queried_session: Option<u32>,
) -> bool {
    let Some(expected) = expected_session else {
        return true;
    };
    if expected == 0 {
        return true;
    }
    matches!(queried_session, Some(actual) if actual == expected)
}

pub(in crate::tray) fn is_pid_in_current_desktop_session(
    pid: u32,
    self_session: Option<u32>,
) -> bool {
    let mut sess: u32 = 0;
    let queried = unsafe { ProcessIdToSessionId(pid, &mut sess) }
        .is_ok()
        .then_some(sess);
    process_matches_desktop_session(self_session, queried)
}

pub(in crate::tray) fn current_desktop_session_id() -> Option<u32> {
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut sess: u32 = 0;
    (unsafe { ProcessIdToSessionId(self_pid, &mut sess) }.is_ok() && sess != 0).then_some(sess)
}

pub(in crate::tray) fn snapshot_running_processes() -> RunningProcessMap {
    let mut by_full_path: HashMap<String, Vec<u32>> = HashMap::new();
    let mut by_file_name: HashMap<String, Vec<u32>> = HashMap::new();
    let self_pid = unsafe { GetCurrentProcessId() };
    let self_session = current_desktop_session_id();

    if let Some(wts_entries) = crate::raii::enumerate_wts_processes() {
        for entry in wts_entries {
            let pid = entry.pid;
            if pid == 0
                || pid == self_pid
                || !process_matches_desktop_session(self_session, Some(entry.session_id))
            {
                continue;
            }
            if !entry.exe_name_lower.is_empty() {
                by_file_name
                    .entry(entry.exe_name_lower)
                    .or_default()
                    .push(pid);
            }
            if let Some(full) = crate::window_tracker::query_process_exe_and_aumid(pid).0 {
                let norm = normalize_path_key(&full);
                if !norm.is_empty() {
                    by_full_path.entry(norm).or_default().push(pid);
                }
            }
        }
        return RunningProcessMap {
            by_full_path,
            by_file_name,
        };
    }

    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) => match OwnedHandle::from_raw(h) {
            Some(g) => g,
            None => {
                return RunningProcessMap {
                    by_full_path,
                    by_file_name,
                };
            }
        },
        _ => {
            return RunningProcessMap {
                by_full_path,
                by_file_name,
            };
        }
    };

    let mut pe = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    if unsafe { Process32FirstW(snap.0, &mut pe) }.is_ok() {
        loop {
            let pid = pe.th32ProcessID;
            if pid != 0 && pid != self_pid && is_pid_in_current_desktop_session(pid, self_session)
            {
                let exe_name = utf16_slice_to_string(&pe.szExeFile)
                    .trim()
                    .to_ascii_lowercase();
                if !exe_name.is_empty() {
                    by_file_name.entry(exe_name).or_default().push(pid);
                }

                if let Some(full) = crate::window_tracker::query_process_exe_and_aumid(pid).0 {
                    let norm = normalize_path_key(&full);
                    if !norm.is_empty() {
                        by_full_path.entry(norm).or_default().push(pid);
                    }
                }
            }

            pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if unsafe { Process32NextW(snap.0, &mut pe) }.is_err() {
                break;
            }
        }
    }

    RunningProcessMap {
        by_full_path,
        by_file_name,
    }
}

/// Lightweight `(exe_filename_lower -> Vec<pid>)` snapshot using `WTSEnumerateProcessesW`
/// (with `CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS)` + `ProcessIdToSessionId` fallback; zero
/// `OpenProcess`, zero registry or disk I/O) used on idle liveness ticks so elevated / PPL and
/// multi-process / service-backed apps detect individual UI process exits immediately even when
/// a Session-0 Windows Service PID remains running.
pub(in crate::tray) fn snapshot_running_exe_pids() -> HashMap<String, Vec<u32>> {
    let mut map: HashMap<String, Vec<u32>> = HashMap::new();
    let self_pid = unsafe { GetCurrentProcessId() };
    let self_session = current_desktop_session_id();

    if let Some(wts_entries) = crate::raii::enumerate_wts_processes() {
        for entry in wts_entries {
            let pid = entry.pid;
            if pid != 0
                && pid != self_pid
                && !entry.exe_name_lower.is_empty()
                && process_matches_desktop_session(self_session, Some(entry.session_id))
            {
                map.entry(entry.exe_name_lower).or_default().push(pid);
            }
        }
        return map;
    }

    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) => match OwnedHandle::from_raw(h) {
            Some(g) => g,
            None => return map,
        },
        _ => return map,
    };
    let mut pe = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap.0, &mut pe) }.is_ok() {
        loop {
            let pid = pe.th32ProcessID;
            if pid != 0 && pid != self_pid && is_pid_in_current_desktop_session(pid, self_session)
            {
                let exe_name = utf16_slice_to_string(&pe.szExeFile)
                    .trim()
                    .to_ascii_lowercase();
                if !exe_name.is_empty() {
                    map.entry(exe_name).or_default().push(pid);
                }
            }
            pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if unsafe { Process32NextW(snap.0, &mut pe) }.is_err() {
                break;
            }
        }
    }
    map
}

/// Fast zero-`OpenProcess` `PID -> lowercase exe filename` lookup map used when targeting
/// `TaskbarCreated` notifications cleanly without waking `explorer.exe` or `lively*.exe`.
pub(in crate::tray) fn snapshot_pid_to_exe_name_lower() -> HashMap<u32, String> {
    let mut map = HashMap::new();
    if let Some(wts_entries) = crate::raii::enumerate_wts_processes() {
        for entry in wts_entries {
            if entry.pid != 0 && !entry.exe_name_lower.is_empty() {
                map.insert(entry.pid, entry.exe_name_lower);
            }
        }
        return map;
    }
    let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(h) => match OwnedHandle::from_raw(h) {
            Some(g) => g,
            None => return map,
        },
        _ => return map,
    };
    let mut pe = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap.0, &mut pe) }.is_ok() {
        loop {
            let pid = pe.th32ProcessID;
            if pid != 0 {
                let exe_name = utf16_slice_to_string(&pe.szExeFile)
                    .trim()
                    .to_ascii_lowercase();
                if !exe_name.is_empty() {
                    map.insert(pid, exe_name);
                }
            }
            pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if unsafe { Process32NextW(snap.0, &mut pe) }.is_err() {
                break;
            }
        }
    }
    map
}
