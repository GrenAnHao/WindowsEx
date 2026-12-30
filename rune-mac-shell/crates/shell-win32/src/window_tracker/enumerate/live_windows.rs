//! Live Win32 top-level window enumeration, cached process identity lookup, and foreground queries.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{FILETIME, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetProcessTimes, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow,
    GetWindow, GetWindowLongPtrW, GetWindowThreadProcessId, InternalGetWindowText, IsIconic,
    IsWindow, IsWindowVisible,
};
use windows::core::{BOOL, PWSTR};

use crate::raii::OwnedHandle;
use crate::{
    ComGuard, PKEY_APP_USER_MODEL_ID, PKEY_APP_USER_MODEL_RELAUNCH_COMMAND, utf16_slice_to_string,
};

use super::super::registry::TrackedWindowRecord;
use super::super::system_status::filetime_to_u64;
use super::filter::{
    WindowFilterInput, has_tasklist_deleted_prop, is_manageable_foreground_window,
    is_taskbar_eligible_window,
};
use super::identity::{
    extract_profile_directory_arg, friendly_app_name, normalize_app_id, normalize_path_key,
};
use super::types::{ForegroundInfo, RunningWindowInfo};

pub(crate) fn read_window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    utf16_slice_to_string(&buf[..len])
}

/// Reads a window's caption directly from the Win32 kernel (`InternalGetWindowText`) without
/// sending a synchronous cross-process `WM_GETTEXT` message (eliminating 5,000 ms hang bombs on
/// unresponsive apps).
pub(crate) fn read_window_title_nonblocking(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 512];
    let copied = unsafe { InternalGetWindowText(hwnd, &mut buf) };
    if copied <= 0 {
        return String::new();
    }
    let len = (copied as usize).min(buf.len());
    utf16_slice_to_string(&buf[..len])
}

/// Returns `true` when `hwnd` has a non-empty kernel caption without sending `WM_GETTEXT`.
pub(crate) fn has_window_title_nonblocking(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let mut buf = [0u16; 2];
    unsafe { InternalGetWindowText(hwnd, &mut buf) > 0 }
}

fn read_window_title(hwnd: HWND) -> String {
    read_window_title_nonblocking(hwnd)
}

pub(crate) fn read_dwm_cloaked(hwnd: HWND) -> u32 {
    let mut cloaked: u32 = 0;
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        )
    };
    if hr.is_ok() { cloaked } else { 0 }
}

#[derive(Clone)]
struct CachedProcessIdentity {
    creation_time: u64,
    exe_path: Option<PathBuf>,
    aumid: Option<String>,
    aumid_queried: bool,
}

fn process_identity_cache() -> &'static Mutex<HashMap<u32, CachedProcessIdentity>> {
    static CACHE: OnceLock<Mutex<HashMap<u32, CachedProcessIdentity>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::with_capacity(64)))
}

fn query_process_creation_time(handle: windows::Win32::Foundation::HANDLE) -> u64 {
    let (mut creation, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    if unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) }.is_ok()
    {
        filetime_to_u64(creation)
    } else {
        0
    }
}

fn query_process_image_path_from_handle(handle: windows::Win32::Foundation::HANDLE) -> Option<PathBuf> {
    let mut path_buf = [0u16; 1024];
    let mut path_len = path_buf.len() as u32;
    if unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path_buf.as_mut_ptr()),
            &mut path_len,
        )
    }
    .is_ok()
        && path_len > 0
    {
        Some(PathBuf::from(utf16_slice_to_string(
            &path_buf[..path_len as usize],
        )))
    } else {
        None
    }
}

fn prune_process_identity_cache_if_full(guard: &mut HashMap<u32, CachedProcessIdentity>) {
    if guard.len() >= 512 {
        guard.retain(|&p, entry| {
            OwnedHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, false, p)
                .map(|h| query_process_creation_time(h.0) == entry.creation_time)
                .unwrap_or(false)
        });
    }
}

/// Resolves `exe_path` for `pid` backed by the process-wide `(pid, creation_time)` cache so
/// repeated Dock activation / tray / Genie lookups avoid repeating `QueryFullProcessImageNameW`
/// (`MountPointManager` IOCTLs) for live session processes.
pub fn query_process_exe_path_cached(pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    let handle = OwnedHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let creation_time = query_process_creation_time(handle.0);
    if creation_time != 0
        && let Ok(guard) = process_identity_cache().lock()
        && let Some((_, cached)) = guard.get_key_value(&pid)
        && cached.creation_time == creation_time
    {
        return cached.exe_path.clone();
    }

    let exe_path = query_process_image_path_from_handle(handle.0);
    if creation_time != 0
        && let Ok(mut guard) = process_identity_cache().lock()
    {
        prune_process_identity_cache_if_full(&mut guard);
        let preserve_aumid = guard.get_key_value(&pid).is_some_and(|(_, existing)| {
            existing.creation_time == creation_time && existing.aumid_queried
        });
        if !preserve_aumid {
            guard.insert(
                pid,
                CachedProcessIdentity {
                    creation_time,
                    exe_path: exe_path.clone(),
                    aumid: None,
                    aumid_queried: false,
                },
            );
        }
    }
    exe_path
}

/// Resolves the owning executable path for `hwnd_raw` using [`query_process_exe_path_cached`].
pub fn query_hwnd_exe_path_cached(hwnd_raw: isize) -> Option<PathBuf> {
    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return None;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    query_process_exe_path_cached(pid)
}

/// Resolves `(exe_path, aumid)` for `pid` with a `(pid, creation_time)` cache so repeated lookups
/// avoid calling `QueryFullProcessImageNameW(..., PROCESS_NAME_WIN32, ...)` — which on Windows 11
/// issues 6 `MountPointManager` IOCTLs (`I/O Other`) per call to translate `\Device\HarddiskVolume*`.
pub(crate) fn query_process_exe_and_aumid(pid: u32) -> (Option<PathBuf>, Option<String>) {
    if pid == 0 {
        return (None, None);
    }
    let Ok(handle) = OwnedHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
        return (None, None);
    };

    let creation_time = query_process_creation_time(handle.0);
    let mut cached_exe: Option<Option<PathBuf>> = None;
    if creation_time != 0
        && let Ok(guard) = process_identity_cache().lock()
        && let Some((_, cached)) = guard.get_key_value(&pid)
        && cached.creation_time == creation_time
    {
        if cached.aumid_queried {
            return (cached.exe_path.clone(), cached.aumid.clone());
        }
        cached_exe = Some(cached.exe_path.clone());
    }

    let exe_path = cached_exe.unwrap_or_else(|| query_process_image_path_from_handle(handle.0));

    let mut aumid_len: u32 = 0;
    let _ = unsafe { GetApplicationUserModelId(handle.0, &mut aumid_len, None) };
    let aumid = if aumid_len > 1 {
        let mut buf = vec![0u16; aumid_len as usize];
        let err = unsafe {
            GetApplicationUserModelId(handle.0, &mut aumid_len, Some(PWSTR(buf.as_mut_ptr())))
        };
        if err.0 == 0 {
            let s = utf16_slice_to_string(&buf);
            if s.is_empty() { None } else { Some(s) }
        } else {
            None
        }
    } else {
        None
    };

    if creation_time != 0
        && let Ok(mut guard) = process_identity_cache().lock()
    {
        prune_process_identity_cache_if_full(&mut guard);
        guard.insert(
            pid,
            CachedProcessIdentity {
                creation_time,
                exe_path: exe_path.clone(),
                aumid: aumid.clone(),
                aumid_queried: true,
            },
        );
    }

    (exe_path, aumid)
}

fn query_window_app_identity(hwnd: HWND) -> (Option<String>, Option<String>) {
    let store: IPropertyStore = match unsafe { SHGetPropertyStoreForWindow(hwnd) } {
        Ok(s) => s,
        Err(_) => return (None, None),
    };
    let aumid = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_ID) }
        .ok()
        .map(|prop| prop.to_string().trim().to_string())
        .filter(|s| !s.is_empty());
    let profile_dir = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_RELAUNCH_COMMAND) }
        .ok()
        .and_then(|prop| extract_profile_directory_arg(&prop.to_string()));
    (aumid, profile_dir)
}

pub(crate) fn query_window_aumid(hwnd: HWND) -> Option<String> {
    query_window_app_identity(hwnd).0
}

/// For UWP `ApplicationFrameWindow` hosts, inspect child `Windows.UI.Core.CoreWindow`
/// to locate the real hosted UWP process PID when available.
pub(in super::super) fn resolve_effective_pid(hwnd: HWND, class_name: &str, host_pid: u32) -> u32 {
    if class_name != "ApplicationFrameWindow" {
        return host_pid;
    }
    struct ChildSearch {
        host_pid: u32,
        found_pid: u32,
    }
    unsafe extern "system" fn enum_child(child: HWND, lparam: LPARAM) -> BOOL {
        let search = unsafe { &mut *(lparam.0 as *mut ChildSearch) };
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(child, Some(&mut pid));
        }
        if pid != 0 && pid != search.host_pid {
            search.found_pid = pid;
            return BOOL(0);
        }
        BOOL(1)
    }

    let mut search = ChildSearch {
        host_pid,
        found_pid: 0,
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(hwnd),
            Some(enum_child),
            LPARAM(&mut search as *mut ChildSearch as isize),
        );
    }
    if search.found_pid != 0 {
        search.found_pid
    } else {
        host_pid
    }
}

/// Queries a single top-level `HWND` against exact Windows Taskbar eligibility rules and returns
/// `Some(TrackedWindowRecord)` if eligible, or `None` if dead, hidden, cloaked, or ineligible.
///
/// Used by both full baseline [`enumerate_taskbar_window_records`] and O(1) incremental WinEvent
/// updates so only the affected window ever invokes DWM, process identity, or `IPropertyStore`.
pub(in super::super) fn query_single_taskbar_window_record(
    hwnd: HWND,
    current_pid: u32,
) -> Option<TrackedWindowRecord> {
    if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return None;
    }
    let raw = hwnd.0 as isize;
    let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    let app_hidden = crate::dock_click::is_hwnd_app_hidden(raw);
    if !is_visible && !app_hidden {
        return None;
    }
    if has_tasklist_deleted_prop(raw) {
        return None;
    }

    let mut host_pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut host_pid));
    }
    let is_own_process = host_pid == current_pid;
    let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
        .map(|h| !h.0.is_null())
        .unwrap_or(false);
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let cloaked = read_dwm_cloaked(hwnd);
    let class_name = read_window_class(hwnd);

    let filter = WindowFilterInput {
        is_visible: is_visible || app_hidden,
        has_owner,
        ex_style,
        cloaked,
        is_own_process,
        class_name: &class_name,
    };
    if !is_taskbar_eligible_window(&filter) {
        return None;
    }

    let title = read_window_title(hwnd);
    let effective_pid = resolve_effective_pid(hwnd, &class_name, host_pid);
    let (exe_path, proc_aumid) = query_process_exe_and_aumid(effective_pid);
    let (win_aumid, profile_directory) = query_window_app_identity(hwnd);

    let window_aumid = win_aumid
        .map(|s| normalize_app_id(&s))
        .filter(|s| !s.is_empty());
    let process_aumid = proc_aumid
        .map(|s| normalize_app_id(&s))
        .filter(|s| !s.is_empty());

    let exe_key = exe_path
        .as_deref()
        .map(normalize_path_key)
        .filter(|s| !s.is_empty());
    let aumid_key = window_aumid.clone().or_else(|| process_aumid.clone());

    let app_id = aumid_key
        .clone()
        .or_else(|| exe_key.clone())
        .unwrap_or_else(|| format!("hwnd:{raw}"));

    let app_name = friendly_app_name(exe_path.as_deref(), &title);
    let is_minimized = unsafe { IsIconic(hwnd) }.as_bool();

    Some(TrackedWindowRecord {
        info: RunningWindowInfo {
            hwnd: raw,
            app_id,
            window_aumid,
            process_aumid,
            title,
            app_name,
            exe_path,
            profile_directory,
            is_minimized,
        },
        pid: effective_pid,
        exe_key,
        aumid_key,
    })
}

/// Enumerates all current top-level taskbar-eligible windows into full [`TrackedWindowRecord`]s.
pub(in super::super) fn enumerate_taskbar_window_records() -> Vec<TrackedWindowRecord> {
    let _com = ComGuard::init_sta();
    let current_pid = unsafe { GetCurrentProcessId() };

    struct EnumState {
        current_pid: u32,
        results: Vec<TrackedWindowRecord>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut EnumState) };
        if let Some(record) = query_single_taskbar_window_record(hwnd, state.current_pid) {
            state.results.push(record);
        }
        BOOL(1)
    }

    let mut state = EnumState {
        current_pid,
        results: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM(&mut state as *mut EnumState as isize),
        );
    }
    state.results
}

/// Enumerates all current top-level taskbar-eligible windows using exact Windows Taskbar rules.
pub fn enumerate_taskbar_windows() -> Vec<RunningWindowInfo> {
    enumerate_taskbar_window_records()
        .into_iter()
        .map(|r| r.info)
        .collect()
}

/// Fast foreground HWND query avoiding STA COM initialization, child-window enumeration,
/// process image path resolution, and cross-process window title IPC. Returns `0` when the
/// foreground window is absent or not a manageable user application window.
pub fn get_foreground_hwnd_fast() -> isize {
    let fg = unsafe { GetForegroundWindow() };
    let raw = fg.0 as isize;
    if raw != 0 && is_manageable_foreground_window(raw) {
        raw
    } else {
        0
    }
}

/// Queries the current foreground window metadata for the Top MenuBar.
///
/// When the desktop wallpaper (`Progman` / `WorkerW` / `SHELLDLL_DefView`), native taskbar/overflow
/// island, minimized window (`IsIconic`), hidden/cloaked/tool/no-activate/zero-client-area helper
/// (e.g. `Snow_shot`), our own shell window, or no window is focused, returns an empty `app_name`
/// and `hwnd = 0` so `MenuBarView` displays the localized desktop fallback ("桌面" / "Desktop") cleanly and
/// `Window` menu actions never target background helpers or `Progman`.
pub fn get_foreground_info() -> ForegroundInfo {
    let _com = ComGuard::init_sta();
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() || !is_manageable_foreground_window(fg.0 as isize) {
        return ForegroundInfo::default();
    }

    let class_name = read_window_class(fg);
    let mut host_pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(fg, Some(&mut host_pid));
    }
    let effective_pid = resolve_effective_pid(fg, &class_name, host_pid);
    let (exe_path, _aumid) = query_process_exe_and_aumid(effective_pid);
    let window_title = read_window_title_nonblocking(fg);

    let process_name = exe_path
        .as_deref()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    let app_name = if exe_path.is_none() && window_title.is_empty() {
        String::new()
    } else {
        friendly_app_name(exe_path.as_deref(), &window_title)
    };

    ForegroundInfo {
        app_name,
        window_title,
        process_name,
        hwnd: fg.0 as isize,
    }
}
