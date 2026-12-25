use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_CANCELLED, HANDLE};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{
    EWX_LOGOFF, EWX_POWEROFF, EWX_REBOOT, EWX_SHUTDOWN, ExitWindowsEx, LockWorkStation,
    SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OTHER,
};
use windows::Win32::System::Threading::GetProcessId;
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Shell::{
    ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_EXECUTABLE, AssocQueryStringW, ILCreateFromPathW,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    SHOpenFolderAndSelectItems, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, ASFW_ANY, AllowSetForegroundWindow, GetSystemMetrics, SM_REMOTESESSION,
    SPI_GETANIMATION, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SW_SHOWNORMAL,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{BOOL, HSTRING, PCWSTR, w};
use windows_registry::CURRENT_USER;
use windows_version::OsVersion;

use crate::raii::{OwnedHandle, OwnedPidl};
use crate::{ComGuard, Result, ShellWin32Error};

const PERSONALIZE_REG_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

/// Checks via `AssocQueryStringW` whether `path` has a registered shell `"open"` association
/// so unassociated regular files do not stall `ShellExecuteExW` on `OpenWith.exe` for ~30s.
pub fn has_file_association(path: &Path) -> bool {
    if path.as_os_str().is_empty() {
        return false;
    }
    if path.is_dir() {
        return true;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()).map(str::trim) else {
        return false;
    };
    if ext.is_empty() {
        return false;
    }
    if ext.eq_ignore_ascii_case("exe")
        || ext.eq_ignore_ascii_case("lnk")
        || ext.eq_ignore_ascii_case("url")
        || ext.eq_ignore_ascii_case("bat")
        || ext.eq_ignore_ascii_case("cmd")
        || ext.eq_ignore_ascii_case("msi")
        || ext.eq_ignore_ascii_case("appref-ms")
    {
        return true;
    }

    let dot_ext = if ext.starts_with('.') {
        ext.to_string()
    } else {
        format!(".{ext}")
    };
    let wide_ext = HSTRING::from(dot_ext.as_str());
    let mut cch: u32 = 0;
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_IGNOREUNKNOWN,
            ASSOCSTR_EXECUTABLE,
            &wide_ext,
            w!("open"),
            None,
            &mut cch,
        )
    };
    (hr.is_ok() || hr.0 == 1) && cch > 1
}

/// Outcome of launching an application, shortcut, file, or URI via Win32 Shell execution.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LaunchResult {
    /// Child process ID when `ShellExecuteExW` created a new process (`SEE_MASK_NOCLOSEPROCESS`),
    /// or `None` when activation was handled via DDE/IPC/existing single-instance host or
    /// Explorer COM de-elevation.
    pub pid: Option<u32>,
}

/// Grants foreground activation permission to spawned child processes before closing a shell
/// launcher overlay (`AllowSetForegroundWindow(ASFW_ANY)`).
pub fn allow_set_foreground_window_any() {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
}

/// Grants foreground activation permission to `pid` (or `ASFW_ANY` when `pid == 0`).
pub fn allow_set_foreground_window_pid(pid: u32) -> bool {
    let target = if pid != 0 { pid } else { ASFW_ANY };
    unsafe { AllowSetForegroundWindow(target) }.is_ok()
}

pub(super) fn extract_process_id_and_close(handle: HANDLE) -> Option<u32> {
    let owned = OwnedHandle::from_raw(handle)?;
    let pid = unsafe { GetProcessId(owned.0) };
    (pid != 0).then_some(pid)
}

/// Returns `true` when `path` is a direct executable/script whose working directory should default
/// to its own parent directory (never overriding `.lnk` / `.url` / `.appref-ms` / URI shells).
pub(super) fn should_use_parent_working_dir(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()).map(str::trim) else {
        return false;
    };
    ext.eq_ignore_ascii_case("exe")
        || ext.eq_ignore_ascii_case("com")
        || ext.eq_ignore_ascii_case("bat")
        || ext.eq_ignore_ascii_case("cmd")
}

fn resolve_shell_execute_working_dir(file: &str) -> Option<PathBuf> {
    let candidate = Path::new(file);
    if candidate.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("WindowsApps"))
    }) {
        return None;
    }
    if candidate.is_absolute() && should_use_parent_working_dir(candidate) && candidate.is_file() {
        return candidate
            .parent()
            .filter(|dir| dir.is_dir())
            .map(Path::to_path_buf);
    }
    None
}

/// Opens a file, directory, or URI safely via `ShellExecuteExW`, pre-checking regular files with
/// [`has_file_association`] and falling back to `notepad.exe` when no association exists.
pub fn open_path_safely(path: &Path) -> Result<()> {
    open_path_safely_with_result(path).map(|_| ())
}

/// Opens a file, directory, or URI safely via `ShellExecuteExW` (`SEE_MASK_NOCLOSEPROCESS`),
/// returning the spawned child [`LaunchResult`] (and closing the process handle safely via RAII).
pub fn open_path_safely_with_result(path: &Path) -> Result<LaunchResult> {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ShellWin32Error::InvalidState(
            "open_path_safely path cannot be empty".into(),
        ));
    }
    shell_execute_with_result(None, trimmed, None)
}

fn shell_execute(file: &str, params: Option<&str>) -> Result<()> {
    shell_execute_with_verb(None, file, params).map(|_| ())
}

/// Executes `file` with optional `verb` and `params` via `ShellExecuteExW` using
/// `SEE_MASK_NOCLOSEPROCESS`, extracting the spawned child PID (if any) and closing the kernel
/// process handle via [`OwnedHandle`].
pub fn shell_execute_with_result(
    verb: Option<&str>,
    file: &str,
    params: Option<&str>,
) -> Result<LaunchResult> {
    shell_execute_with_verb(verb, file, params)
}

fn shell_execute_with_verb(
    verb: Option<&str>,
    file: &str,
    params: Option<&str>,
) -> Result<LaunchResult> {
    if verb.is_none() && params.is_none() && !file.eq_ignore_ascii_case("notepad.exe") {
        let candidate = Path::new(file);
        if candidate.is_file() && !has_file_association(candidate) {
            let quoted = format!("\"{}\"", candidate.display());
            return shell_execute_with_verb(None, "notepad.exe", Some(&quoted));
        }
    }
    let _com = ComGuard::init_sta();
    let wide_verb = verb.map(HSTRING::from);
    let wide_file = HSTRING::from(file);
    let wide_params = params.map(HSTRING::from);
    let wide_dir =
        resolve_shell_execute_working_dir(file).map(|dir| HSTRING::from(dir.as_os_str()));

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: wide_verb
            .as_ref()
            .map(|v| PCWSTR(v.as_ptr()))
            .unwrap_or(PCWSTR::null()),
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
    if let Err(err) = unsafe { ShellExecuteExW(&mut sei) } {
        let _ = OwnedHandle::from_raw(sei.hProcess);
        sei.hProcess = HANDLE::default();
        if let Some(explicit_verb) = verb {
            // Never retry after an explicit `runas` UAC refusal (`ERROR_CANCELLED`).
            if explicit_verb.eq_ignore_ascii_case("runas")
                && err.code() == ERROR_CANCELLED.to_hresult()
            {
                return Ok(LaunchResult::default());
            }
            return Err(ShellWin32Error::win32("ShellExecuteExW", err));
        }
        sei.lpVerb = w!("open");
        unsafe { ShellExecuteExW(&mut sei) }
            .map_err(|e| ShellWin32Error::win32("ShellExecuteExW", e))?;
    }
    let pid = extract_process_id_and_close(sei.hProcess);
    Ok(LaunchResult { pid })
}

/// Opens Windows Settings (`ms-settings:`).
pub fn open_system_settings() -> Result<()> {
    open_settings_uri("ms-settings:")
}

/// Opens a specific Windows Settings URI (e.g. `ms-settings:bluetooth`, `ms-settings:network`).
pub fn open_settings_uri(uri: &str) -> Result<()> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return Err(ShellWin32Error::InvalidState(
            "settings URI cannot be empty".into(),
        ));
    }
    shell_execute(trimmed, None)
}

/// Launches Windows Task Manager (`taskmgr.exe`).
pub fn open_task_manager() -> Result<()> {
    shell_execute("taskmgr.exe", None)
}

/// Launches Windows System Information (`msinfo32.exe`) for `Option/Alt + About This Mac`.
pub fn open_system_information() -> Result<()> {
    shell_execute("msinfo32.exe", None)
}

/// Opens Windows Settings -> Apps -> Installed apps (`ms-settings:appsfeatures`).
pub fn open_installed_apps() -> Result<()> {
    open_settings_uri("ms-settings:appsfeatures")
}

/// Opens Windows Settings -> System -> Power & sleep (`ms-settings:powersleep`).
pub fn open_power_options() -> Result<()> {
    open_settings_uri("ms-settings:powersleep")
}

/// Opens Windows Settings -> System -> About (`ms-settings:about`).
pub fn open_system_about_settings() -> Result<()> {
    open_settings_uri("ms-settings:about")
}

/// Opens Windows Settings -> Network & internet (`ms-settings:network-status`).
pub fn open_network_connections() -> Result<()> {
    open_settings_uri("ms-settings:network-status")
}

/// Opens the classic Network Connections Control Panel applet (`ncpa.cpl`).
pub fn open_network_adapters_cpl() -> Result<()> {
    shell_execute("ncpa.cpl", None)
}

/// Launches Windows Event Viewer (`eventvwr.exe`, falling back to `eventvwr.msc`).
pub fn open_event_viewer() -> Result<()> {
    shell_execute("eventvwr.exe", None).or_else(|_| shell_execute("eventvwr.msc", None))
}

/// Launches Windows Device Manager (`devmgmt.msc`, falling back to `control.exe /name Microsoft.DeviceManager`).
pub fn open_device_manager() -> Result<()> {
    shell_execute("devmgmt.msc", None)
        .or_else(|_| shell_execute("control.exe", Some("/name Microsoft.DeviceManager")))
}

/// Launches Windows Disk Management (`diskmgmt.msc`).
pub fn open_disk_management() -> Result<()> {
    shell_execute("diskmgmt.msc", None)
}

/// Launches Windows Computer Management (`compmgmt.msc`).
pub fn open_computer_management() -> Result<()> {
    shell_execute("compmgmt.msc", None)
}

/// Pure resolver choosing Windows Terminal (`wt.exe` under `%LOCALAPPDATA%\Microsoft\WindowsApps`
/// or on `PATH`) when installed, falling back cleanly to `powershell.exe`.
pub fn resolve_terminal_executable_with<F>(
    local_app_data: Option<&Path>,
    path_env: Option<&std::ffi::OsStr>,
    path_exists: F,
) -> String
where
    F: Fn(&Path) -> bool,
{
    if let Some(lad) = local_app_data {
        let candidate = lad.join("Microsoft").join("WindowsApps").join("wt.exe");
        if path_exists(&candidate) {
            return candidate.to_string_lossy().into_owned();
        }
    }
    if let Some(paths) = path_env {
        for dir in std::env::split_paths(paths) {
            let candidate = dir.join("wt.exe");
            if path_exists(&candidate) {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    "powershell.exe".to_string()
}

/// Resolves the preferred system terminal executable (`wt.exe` when installed, else `powershell.exe`).
///
/// Uses `std::fs::symlink_metadata` so 0-byte `WindowsApps` `AppExecLink` stubs are detected reliably.
pub fn resolve_terminal_executable() -> String {
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let path_env = std::env::var_os("PATH");
    resolve_terminal_executable_with(local_app_data.as_deref(), path_env.as_deref(), |p| {
        std::fs::symlink_metadata(p).is_ok()
    })
}

/// Launches Windows Terminal (or `powershell.exe` fallback), optionally elevated via `"runas"`.
pub fn open_terminal(elevated: bool) -> Result<()> {
    let exe = resolve_terminal_executable();
    let verb = if elevated { "runas" } else { "open" };
    shell_execute_with_verb(Some(verb), &exe, None).map(|_| ())
}

/// Opens a new File Explorer window (matching Windows `Win+X` File Explorer CLSID).
pub fn open_file_explorer() -> Result<()> {
    shell_execute(
        "explorer.exe",
        Some("shell:::{52205fd8-5dfb-447d-801a-d0b52f2e83e1}"),
    )
}

/// Opens native Windows Search (`shell:::{2559a1f8-21d7-11d4-bdaf-00c04f60b9f0}`).
pub fn open_windows_search() -> Result<()> {
    shell_execute(
        "explorer.exe",
        Some("shell:::{2559a1f8-21d7-11d4-bdaf-00c04f60b9f0}"),
    )
}

/// Opens the native Windows Run dialog (`Win+R` / `shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}`).
pub fn open_run_dialog() -> Result<()> {
    shell_execute(
        "explorer.exe",
        Some("shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}"),
    )
}

/// Toggles "Show Desktop" (`Win+D` / `shell:::{3080F90D-D7AD-11D9-BD98-0000947B0257}`).
pub fn toggle_show_desktop() -> Result<()> {
    shell_execute(
        "explorer.exe",
        Some("shell:::{3080F90D-D7AD-11D9-BD98-0000947B0257}"),
    )
}

/// Queries the Windows OS "Animation effects" / client area animation setting via
/// `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)`.
///
/// Note on Win32 semantics: `SPI_GETCLIENTAREAANIMATION` writes `TRUE` (`!= 0`) to `BOOL`
/// when client-area animations are **enabled**, and `FALSE` (`0`) when animations are
/// **disabled** ("Turn off all unnecessary animations" / Reduce Motion active).
/// Therefore this function returns `reduce_motion = !anim_enabled.as_bool()`, defaulting to
/// `false` if the query fails.
pub fn query_system_reduce_motion() -> bool {
    let mut anim_enabled = BOOL(1);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut anim_enabled as *mut BOOL as *mut c_void),
            Default::default(),
        )
    }
    .is_ok();
    if ok {
        !anim_enabled.as_bool()
    } else {
        false
    }
}

/// Queries Windows' minimize/restore window animation setting (`ANIMATIONINFO.iMinAnimate`)
/// via `SystemParametersInfoW(SPI_GETANIMATION)`.
///
/// Returns `true` when Windows minimize/restore animations are enabled (`iMinAnimate != 0`),
/// `false` when disabled (`iMinAnimate == 0`), conservatively defaulting to `true` if the OS
/// query fails.
pub fn query_system_min_animate() -> bool {
    if crate::genie_guards::is_min_animate_currently_suppressed()
        || crate::genie_hook::is_legacy_min_animate_suppressed()
    {
        return true;
    }
    let mut ai = ANIMATIONINFO {
        cbSize: size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: 1,
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETANIMATION,
            ai.cbSize,
            Some((&mut ai as *mut ANIMATIONINFO).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if ok { ai.iMinAnimate != 0 } else { true }
}

/// Pure combiner returning `true` when OS window animations are disabled via either
/// `!SPI_GETCLIENTAREAANIMATION` (`system_reduce_motion == true`) OR
/// `ANIMATIONINFO.iMinAnimate == 0` (`system_min_animate == false`).
#[inline]
pub const fn resolve_system_window_animations_disabled(
    system_reduce_motion: bool,
    system_min_animate: bool,
) -> bool {
    system_reduce_motion || !system_min_animate
}

/// Returns `true` if Windows OS window animations are disabled via either:
/// - `SPI_GETCLIENTAREAANIMATION == FALSE` (`query_system_reduce_motion() == true`), OR
/// - `SPI_GETANIMATION` reporting `ANIMATIONINFO.iMinAnimate == 0` (`!query_system_min_animate()`).
pub fn query_system_window_animations_disabled() -> bool {
    resolve_system_window_animations_disabled(
        query_system_reduce_motion(),
        query_system_min_animate(),
    )
}

/// Pure resolver combining the Windows `Personalize\EnableTransparency` registry DWORD
/// (`Some(0)` = Transparency Effects off) and OS High Contrast (`HCF_HIGHCONTRASTON`).
#[inline]
pub const fn resolve_reduce_transparency(
    enable_transparency_reg: Option<u32>,
    high_contrast_active: bool,
) -> bool {
    high_contrast_active || matches!(enable_transparency_reg, Some(0))
}

fn reg_read_hkcu_dword(subkey: &str, value_name: &str) -> Option<u32> {
    CURRENT_USER.open(subkey).ok()?.get_u32(value_name).ok()
}

/// Reads `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`
/// via `windows-registry` (zero `unsafe`). Returns `true` for Light Mode, `false` for Dark Mode
/// (defaulting to `false` if unavailable).
pub fn read_apps_use_light_theme() -> bool {
    reg_read_hkcu_dword(PERSONALIZE_REG_KEY, "AppsUseLightTheme").is_some_and(|v| v != 0)
}

/// Reads `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\SystemUsesLightTheme`
/// via `windows-registry` (zero `unsafe`). Returns `true` for Light Mode, `false` for Dark Mode
/// (defaulting to `false` if unavailable).
pub fn read_system_uses_light_theme() -> bool {
    reg_read_hkcu_dword(PERSONALIZE_REG_KEY, "SystemUsesLightTheme").is_some_and(|v| v != 0)
}

/// Reads `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\EnableTransparency`
/// via `windows-registry` (zero `unsafe`). Returns `true` when transparency effects are enabled
/// (defaulting to `true` if the value is absent).
pub fn read_enable_transparency() -> bool {
    reg_read_hkcu_dword(PERSONALIZE_REG_KEY, "EnableTransparency").unwrap_or(1) != 0
}

/// Returns the true Windows kernel `(major, minor, build)` tuple via `windows-version`
/// (`RtlGetVersion`), immune to app-manifest compatibility shims and Registry spoofing.
#[inline]
pub fn current_os_version() -> (u32, u32, u32) {
    let ver = OsVersion::current();
    (ver.major, ver.minor, ver.build)
}

/// Queries Windows 11 Accessibility & Personalization settings to determine whether
/// `Reduce Transparency` should be active:
/// - `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\EnableTransparency == 0`
///   ("Settings -> Accessibility -> Visual effects -> Transparency effects: Off")
/// - OR `SystemParametersInfoW(SPI_GETHIGHCONTRAST)` reports `HCF_HIGHCONTRASTON`.
///
/// Defaults to `false` (Liquid Glass transparency enabled) if queries are unavailable.
pub fn query_system_reduce_transparency() -> bool {
    let enable_transparency = reg_read_hkcu_dword(PERSONALIZE_REG_KEY, "EnableTransparency");
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let high_contrast = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some(&mut hc as *mut HIGHCONTRASTW as *mut c_void),
            Default::default(),
        )
    }
    .is_ok()
        && (hc.dwFlags.0 & HCF_HIGHCONTRASTON.0) != 0;
    resolve_reduce_transparency(enable_transparency, high_contrast)
}

/// Returns `true` when the current Windows session is an active Remote Desktop (`RDP`)
/// session (`GetSystemMetrics(SM_REMOTESESSION) != 0`).
#[inline]
pub fn query_is_remote_rdp_session() -> bool {
    // SAFETY: Read-only Win32 system metric query.
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

/// Locks the Windows workstation (`LockWorkStation`).
pub fn lock_workstation() -> Result<()> {
    unsafe { LockWorkStation() }.map_err(|e| ShellWin32Error::win32("LockWorkStation", e))
}

/// Suspends (sleeps) the system via `PowrProf.dll` (`SetSuspendState(false, false, false)`).
pub fn sleep_system() -> Result<()> {
    let ok = unsafe { SetSuspendState(false, false, false) };
    if ok {
        Ok(())
    } else {
        Err(ShellWin32Error::InvalidState(
            "SetSuspendState returned FALSE".into(),
        ))
    }
}

/// Restores taskbar/WorkArea/WPN state via [`crate::emergency_restore_all`] and signs out the
/// current Windows user session (`ExitWindowsEx(EWX_LOGOFF, ...)`).
pub fn sign_out_user() -> Result<()> {
    crate::emergency_restore_all();
    unsafe {
        ExitWindowsEx(
            EWX_LOGOFF,
            SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED,
        )
    }
    .map_err(|e| ShellWin32Error::win32("ExitWindowsEx(EWX_LOGOFF)", e))
}

/// Restores taskbar/WorkArea/WPN state, enables `SE_SHUTDOWN_NAME`, and restarts Windows
/// (`ExitWindowsEx(EWX_REBOOT, ...)`).
pub fn restart_system() -> Result<()> {
    crate::emergency_restore_all();
    crate::raii::enable_current_process_shutdown_privilege()?;
    unsafe {
        ExitWindowsEx(
            EWX_REBOOT,
            SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED,
        )
    }
    .map_err(|e| ShellWin32Error::win32("ExitWindowsEx(EWX_REBOOT)", e))
}

/// Restores taskbar/WorkArea/WPN state, enables `SE_SHUTDOWN_NAME`, and powers off Windows
/// (`ExitWindowsEx(EWX_SHUTDOWN | EWX_POWEROFF, ...)`).
pub fn shutdown_system() -> Result<()> {
    crate::emergency_restore_all();
    crate::raii::enable_current_process_shutdown_privilege()?;
    unsafe {
        ExitWindowsEx(
            EWX_SHUTDOWN | EWX_POWEROFF,
            SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED,
        )
    }
    .map_err(|e| ShellWin32Error::win32("ExitWindowsEx(EWX_SHUTDOWN)", e))
}

/// Reveals `path` selected inside File Explorer using `ILCreateFromPathW` +
/// `SHOpenFolderAndSelectItems` + `ILFree` (reusing an existing Explorer window when possible,
/// falling back to `explorer.exe /select,"..."` if PIDL creation fails).
pub fn reveal_in_explorer(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty() {
        return Err(ShellWin32Error::InvalidState(
            "reveal_in_explorer path cannot be empty".into(),
        ));
    }
    let _com = ComGuard::init_sta();
    let wide = HSTRING::from(path.as_os_str());
    let pidl_raw = unsafe { ILCreateFromPathW(&wide) };
    if let Some(pidl) = OwnedPidl::from_raw(pidl_raw)
        && unsafe { SHOpenFolderAndSelectItems(pidl.as_ptr(), None, 0) }.is_ok()
    {
        return Ok(());
    }
    let arg = format!("/select,\"{}\"", path.display());
    shell_execute("explorer.exe", Some(&arg))
}
