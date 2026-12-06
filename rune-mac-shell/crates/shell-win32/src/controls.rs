//! Interactive MenuBar System Actions, About This PC Telemetry, Live Desktop Icons Toggle,
//! Foreground Window Tiling & Management, and Location-Free Native Wi-Fi Status.
//!
//! CoreAudio master volume/mute, display brightness, and WinRT GSMTC media transport live
//! exclusively in `crates/shell-app/src/os_services/`.

use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_registry::{CURRENT_USER, LOCAL_MACHINE};
use windows_version::OsVersion;
use windows::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_SUCCESS, HANDLE, HWND, LPARAM, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::NetworkManagement::WiFi::{
    WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST, WLAN_OPCODE_VALUE_TYPE,
    WlanEnumInterfaces, WlanOpenHandle, WlanQueryInterface, wlan_interface_state_connected,
    wlan_interface_state_not_ready, wlan_intf_opcode_current_connection,
};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{
    EWX_LOGOFF, EWX_POWEROFF, EWX_REBOOT, EWX_SHUTDOWN, ExitWindowsEx, LockWorkStation,
    SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OTHER,
};
use windows::Win32::System::SystemInformation::{
    GetSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, PROCESS_TERMINATE, TerminateProcess,
};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Shell::{
    ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_EXECUTABLE, AssocQueryStringW, ILCreateFromPathW,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, ASFW_ANY, AllowSetForegroundWindow, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, PostMessageW, SC_MINIMIZE, SPI_GETANIMATION,
    SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SPI_GETWORKAREA, SW_HIDE, SW_MAXIMIZE,
    SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowPos, ShowWindow, ShowWindowAsync,
    SystemParametersInfoW, WM_SYSCOMMAND, WS_EX_TOPMOST, WS_SYSMENU,
};
use windows::core::{BOOL, HSTRING, PCWSTR, w};

use crate::explorer_guard::{
    ExplorerGuard, find_desktop_listview_hwnd, register_hidden_hwnd, unregister_hidden_hwnd,
};
use crate::raii::{OwnedHandle, OwnedPidl, OwnedWlanHandle, WlanMemoryGuard};
use crate::window_tracker::{focus_window_hwnd, query_process_exe_and_aumid};
use crate::{ComGuard, Result, ShellWin32Error, utf16_slice_to_string};

const PERSONALIZE_REG_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

// ---------------------------------------------------------------------------
// System Actions & About This PC
// ---------------------------------------------------------------------------

/// Hardware and OS summary displayed in the macOS-style "About This PC" panel.
#[derive(Debug, Clone, PartialEq)]
pub struct AboutPcInfo {
    pub os_name: String,
    pub os_build: String,
    pub cpu_name: String,
    pub logical_cores: u32,
    pub total_ram_gb: f32,
    pub gpu_name: String,
}

impl AboutPcInfo {
    /// Formats installed RAM cleanly (e.g. `"32 GB"` or `"15.8 GB"`).
    pub fn ram_summary(&self) -> String {
        let rounded = self.total_ram_gb.round();
        if (self.total_ram_gb - rounded).abs() < 0.15 {
            format!("{} GB", rounded as u32)
        } else {
            format!("{:.1} GB", self.total_ram_gb)
        }
    }
}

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

/// Grants foreground activation permission to spawned child processes before closing a shell
/// launcher overlay (`AllowSetForegroundWindow(ASFW_ANY)`).
pub fn allow_set_foreground_window_any() {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
}

/// Returns `true` when `path` is a direct executable/script whose working directory should default
/// to its own parent directory (never overriding `.lnk` / `.url` / `.appref-ms` / URI shells).
fn should_use_parent_working_dir(path: &Path) -> bool {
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
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ShellWin32Error::InvalidState(
            "open_path_safely path cannot be empty".into(),
        ));
    }
    shell_execute(trimmed, None)
}

fn shell_execute(file: &str, params: Option<&str>) -> Result<()> {
    shell_execute_with_verb(None, file, params)
}

fn shell_execute_with_verb(verb: Option<&str>, file: &str, params: Option<&str>) -> Result<()> {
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
    let wide_dir = resolve_shell_execute_working_dir(file).map(|dir| HSTRING::from(dir.as_os_str()));

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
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
        if let Some(explicit_verb) = verb {
            // Never retry after an explicit `runas` UAC refusal (`ERROR_CANCELLED`).
            if explicit_verb.eq_ignore_ascii_case("runas")
                && err.code() == ERROR_CANCELLED.to_hresult()
            {
                return Ok(());
            }
            return Err(ShellWin32Error::win32("ShellExecuteExW", err));
        }
        sei.lpVerb = w!("open");
        unsafe { ShellExecuteExW(&mut sei) }
            .map_err(|e| ShellWin32Error::win32("ShellExecuteExW", e))?;
    }
    Ok(())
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
    shell_execute_with_verb(Some(verb), &exe, None)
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

fn reg_read_hklm_string(subkey: &str, value_name: &str) -> Option<String> {
    let key = LOCAL_MACHINE.open(subkey).ok()?;
    let s = key.get_string(value_name).ok()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn reg_read_hklm_dword(subkey: &str, value_name: &str) -> Option<u32> {
    LOCAL_MACHINE.open(subkey).ok()?.get_u32(value_name).ok()
}

fn reg_read_hkcu_dword(subkey: &str, value_name: &str) -> Option<u32> {
    CURRENT_USER.open(subkey).ok()?.get_u32(value_name).ok()
}

fn query_primary_gpu_name() -> String {
    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(f) => f,
        Err(_) => return "Unknown GPU".into(),
    };

    let mut fallback: Option<String> = None;
    let mut idx: u32 = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
        idx += 1;
        if let Ok(desc) = unsafe { adapter.GetDesc1() } {
            let name = utf16_slice_to_string(&desc.Description).trim().to_string();
            if name.is_empty() {
                continue;
            }
            let is_software = (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0;
            if !is_software {
                return name;
            }
            if fallback.is_none() {
                fallback = Some(name);
            }
        }
    }

    fallback.unwrap_or_else(|| "Unknown GPU".into())
}

/// Reads OS version/build, CPU name, logical core count, total physical RAM, and primary GPU
/// directly from `windows-version`, `windows-registry`, SystemInformation, and DXGI without
/// spawning external shells.
pub fn get_about_pc_summary() -> AboutPcInfo {
    let cv_key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let raw_product = reg_read_hklm_string(cv_key, "ProductName")
        .unwrap_or_else(|| "Windows".to_string());
    let display_ver = reg_read_hklm_string(cv_key, "DisplayVersion").unwrap_or_default();
    let (_major, _minor, build_num) = current_os_version();
    let build_str = build_num.to_string();
    let ubr = reg_read_hklm_dword(cv_key, "UBR");

    // Windows 11 keeps "Windows 10" in Registry ProductName for app-compat; promote when build >= 22000.
    let mut os_name = if build_num >= 22000 && raw_product.contains("Windows 10") {
        raw_product.replacen("Windows 10", "Windows 11", 1)
    } else {
        raw_product
    };
    if !display_ver.is_empty() && !os_name.contains(&display_ver) {
        os_name = format!("{os_name} ({display_ver})");
    }

    let os_build = match ubr {
        Some(rev) => format!("{build_str}.{rev}"),
        None => build_str,
    };

    let cpu_name = reg_read_hklm_string(
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "ProcessorNameString",
    )
    .unwrap_or_else(|| "Unknown Processor".to_string());

    let mut sys_info = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut sys_info) };
    let logical_cores = if sys_info.dwNumberOfProcessors > 0 {
        sys_info.dwNumberOfProcessors
    } else {
        std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1)
    };

    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let total_ram_gb = if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() {
        (mem.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0)) as f32
    } else {
        0.0
    };

    let gpu_name = query_primary_gpu_name();

    AboutPcInfo {
        os_name,
        os_build,
        cpu_name,
        logical_cores,
        total_ram_gb,
        gpu_name,
    }
}

// ---------------------------------------------------------------------------
// Desktop Icons Live Toggle (Synced with ExplorerGuard Restore Registry)
// ---------------------------------------------------------------------------

/// Returns `true` if the Windows desktop icon `SysListView32` is currently visible.
pub fn are_desktop_icons_visible() -> bool {
    let Some(lv) = find_desktop_listview_hwnd() else {
        return false;
    };
    unsafe { IsWindowVisible(HWND(lv as *mut c_void)) }.as_bool()
}

/// Shows or hides desktop icons (`Progman`/`WorkerW -> SHELLDLL_DefView -> SysListView32`)
/// while keeping `explorer_guard`'s emergency restore registry synchronized so exit, panic,
/// Ctrl+C, or `Ctrl + Alt + Shift + Q` ALWAYS restores hidden desktop icons.
pub fn set_desktop_icons_visible(visible: bool) -> Result<bool> {
    let lv = find_desktop_listview_hwnd().ok_or_else(|| {
        ShellWin32Error::NotFound("desktop SysListView32 window not found".into())
    })?;
    let hwnd = HWND(lv as *mut c_void);

    if visible {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        unregister_hidden_hwnd(lv);
    } else {
        // Ensure panic/Ctrl+C hooks are active and record HWND BEFORE hiding.
        ExplorerGuard::install_panic_and_ctrlc_hooks();
        register_hidden_hwnd(lv);
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }

    Ok(unsafe { IsWindowVisible(hwnd) }.as_bool())
}

// ---------------------------------------------------------------------------
// Foreground Window Tiling & Management
// ---------------------------------------------------------------------------

/// High-level window management operations for the MenuBar `Window` menu and Dock context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAction {
    TileLeftHalf,
    TileRightHalf,
    Center75Percent,
    Maximize,
    Minimize,
    ToggleTopmost,
    Close,
    ForceQuit,
    Focus,
}

/// Pure tiling geometry modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileMode {
    LeftHalf,
    RightHalf,
    Center75Percent,
}

/// Computes the target Win32 `SetWindowPos` outer rectangle `(left, top, right, bottom)` for a
/// tiling mode within `work_area`, compensating for invisible DWM border `frame_insets`
/// `(left_inset, top_inset, right_inset, bottom_inset)` so tiled windows sit flush.
pub fn compute_tiled_rect(
    work_area: (i32, i32, i32, i32),
    mode: TileMode,
    frame_insets: (i32, i32, i32, i32),
) -> (i32, i32, i32, i32) {
    let (wl, wt, wr, wb) = work_area;
    let w = (wr - wl).max(1);
    let h = (wb - wt).max(1);

    let (vis_l, vis_t, vis_r, vis_b) = match mode {
        TileMode::LeftHalf => {
            let mid = wl + w / 2;
            (wl, wt, mid, wb)
        }
        TileMode::RightHalf => {
            let mid = wl + w / 2;
            (mid, wt, wr, wb)
        }
        TileMode::Center75Percent => {
            let target_w = ((w as f32) * 0.75).round() as i32;
            let target_h = ((h as f32) * 0.75).round() as i32;
            let l = wl + (w - target_w) / 2;
            let t = wt + (h - target_h) / 2;
            (l, t, l + target_w, t + target_h)
        }
    };

    let (il, it, ir, ib) = frame_insets;
    (vis_l - il, vis_t - it, vis_r + ir, vis_b + ib)
}

fn validate_live_hwnd(hwnd: isize) -> Result<HWND> {
    if hwnd == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    let h = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool() {
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {hwnd:#x} is not a valid window"
        )));
    }
    Ok(h)
}

fn query_work_area_for_hwnd(hwnd: HWND) -> RECT {
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return mi.rcWork;
    }

    let mut rc = RECT::default();
    if unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rc as *mut RECT as *mut c_void),
            Default::default(),
        )
    }
    .is_ok()
    {
        return rc;
    }

    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    }
}

fn query_dwm_frame_insets(hwnd: HWND) -> (i32, i32, i32, i32) {
    let mut win_rc = RECT::default();
    let mut ext_rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut win_rc) }.is_err() {
        return (0, 0, 0, 0);
    }
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext_rc as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    };
    if hr.is_err() {
        return (0, 0, 0, 0);
    }
    (
        (ext_rc.left - win_rc.left).max(0),
        (ext_rc.top - win_rc.top).max(0),
        (win_rc.right - ext_rc.right).max(0),
        (win_rc.bottom - ext_rc.bottom).max(0),
    )
}

fn apply_tile(hwnd_raw: isize, mode: TileMode) -> Result<()> {
    let hwnd = validate_live_hwnd(hwnd_raw)?;
    if unsafe { IsIconic(hwnd) }.as_bool() {
        // Minimized window: use single-command atomic restore (never fires SW_RESTORE + SC_RESTORE).
        let _ = crate::dock_click::restore_minimized_window_atomic(hwnd_raw);
    } else if unsafe { IsZoomed(hwnd) }.as_bool() {
        // Non-iconic maximized window: unmaximize before applying tiled rect (single call, no SC_RESTORE).
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }
    let work = query_work_area_for_hwnd(hwnd);
    let insets = query_dwm_frame_insets(hwnd);
    let (l, t, r, b) = compute_tiled_rect(
        (work.left, work.top, work.right, work.bottom),
        mode,
        insets,
    );
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            l,
            t,
            (r - l).max(1),
            (b - t).max(1),
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    }
    .map_err(|e| ShellWin32Error::win32("SetWindowPos(tile)", e))
}

/// Tiles `hwnd` cleanly into the left half of its monitor work area (respecting the MenuBar AppBar).
pub fn tile_window_left_half(hwnd: isize) -> Result<()> {
    apply_tile(hwnd, TileMode::LeftHalf)
}

/// Tiles `hwnd` cleanly into the right half of its monitor work area (respecting the MenuBar AppBar).
pub fn tile_window_right_half(hwnd: isize) -> Result<()> {
    apply_tile(hwnd, TileMode::RightHalf)
}

/// Centers `hwnd` at 75% width and 75% height of its monitor work area.
pub fn center_window_75_percent(hwnd: isize) -> Result<()> {
    apply_tile(hwnd, TileMode::Center75Percent)
}

/// Maximizes `hwnd`.
pub fn maximize_window(hwnd: isize) -> Result<()> {
    let h = validate_live_hwnd(hwnd)?;
    unsafe {
        let _ = ShowWindow(h, SW_MAXIMIZE);
    }
    Ok(())
}

/// Minimizes `hwnd` cleanly via the non-blocking taskbar command `WM_SYSCOMMAND(SC_MINIMIZE)`
/// (which Windows permits across integrity levels for elevated apps such as `argus-admin.exe` and
/// Administrator PowerShell where `ShowWindow(SW_MINIMIZE)` fails with `ERROR_ACCESS_DENIED`),
/// falling back to `ShowWindowAsync(SW_MINIMIZE)` for frameless windows without `WS_SYSMENU`.
pub fn minimize_window(hwnd: isize) -> Result<()> {
    let h = validate_live_hwnd(hwnd)?;
    if unsafe { IsIconic(h) }.as_bool() {
        return Ok(());
    }
    let style = unsafe { GetWindowLongPtrW(h, GWL_STYLE) } as u32;
    let posted = unsafe {
        PostMessageW(
            Some(h),
            WM_SYSCOMMAND,
            WPARAM(SC_MINIMIZE as usize),
            LPARAM(0),
        )
    }
    .is_ok();
    if !posted || (style & WS_SYSMENU.0) == 0 {
        unsafe {
            let _ = ShowWindowAsync(h, SW_MINIMIZE);
        }
    }
    Ok(())
}

/// Returns `true` if `hwnd` is a valid live window currently minimized (`IsIconic`).
pub fn is_window_minimized(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    unsafe { IsWindow(Some(h)).as_bool() && IsIconic(h).as_bool() }
}

/// Returns `true` if `hwnd` currently has the `WS_EX_TOPMOST` ("Always on Top") flag.
pub fn is_window_topmost(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool() {
        return false;
    }
    let ex = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32;
    (ex & WS_EX_TOPMOST.0) != 0
}

/// Toggles `WS_EX_TOPMOST` ("Always on Top") on `hwnd` and returns the new topmost state.
pub fn toggle_window_topmost(hwnd: isize) -> Result<bool> {
    let h = validate_live_hwnd(hwnd)?;
    let make_topmost = !is_window_topmost(hwnd);
    let insert_after = if make_topmost {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    unsafe {
        SetWindowPos(
            h,
            Some(insert_after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    }
    .map_err(|e| ShellWin32Error::win32("SetWindowPos(topmost)", e))?;
    Ok(make_topmost)
}

/// Politely requests `hwnd` to close via `WM_SYSCOMMAND(SC_CLOSE)` / `WM_CLOSE`.
pub fn close_window(hwnd: isize) -> Result<()> {
    crate::window_tracker::post_polite_close_to_hwnd(hwnd).map(|_| ())
}

/// Returns `true` if `exe_path` points to a critical Windows shell/system process that must
/// NEVER be force-terminated (notably `explorer.exe`).
pub(crate) fn is_protected_system_process(exe_path: Option<&Path>) -> bool {
    let Some(name) = exe_path
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
    else {
        return false;
    };
    matches!(
        name.to_ascii_lowercase().as_str(),
        "explorer.exe" | "dwm.exe" | "csrss.exe" | "winlogon.exe" | "lsass.exe" | "smss.exe"
    )
}

/// Terminates a single PID after refusing self and protected Windows processes (`explorer.exe`).
pub(crate) fn terminate_pid_safely(pid: u32) -> Result<()> {
    if pid == 0 {
        return Err(ShellWin32Error::InvalidState("invalid PID 0".into()));
    }
    let self_pid = unsafe { GetCurrentProcessId() };
    if pid == self_pid {
        return Err(ShellWin32Error::InvalidState(
            "refusing to force-quit current shell process".into(),
        ));
    }
    let (exe_path, _) = query_process_exe_and_aumid(pid);
    if is_protected_system_process(exe_path.as_deref()) {
        return Err(ShellWin32Error::InvalidState(format!(
            "refusing to force-quit protected Windows process ({})",
            exe_path
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| format!("pid {pid}"))
        )));
    }
    let handle = OwnedHandle::open_process(PROCESS_TERMINATE, false, pid)?;
    unsafe { TerminateProcess(handle.0, 1) }
        .map_err(|e| ShellWin32Error::win32("TerminateProcess", e))
}

/// Force-terminates the process owning `hwnd`, strictly refusing `explorer.exe`, critical
/// Windows processes, and our own shell PID.
pub fn force_quit_window_process(hwnd: isize) -> Result<()> {
    let h = validate_live_hwnd(hwnd)?;
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(h, Some(&mut pid));
    }
    terminate_pid_safely(pid)
}

/// Restores `hwnd` if minimized and brings it reliably to the foreground.
pub fn focus_specific_hwnd(hwnd: isize) -> Result<()> {
    let h = validate_live_hwnd(hwnd)?;
    focus_window_hwnd(h);
    Ok(())
}

/// Dispatches a [`WindowAction`] onto `hwnd`.
pub fn execute_window_action(hwnd: isize, action: WindowAction) -> Result<()> {
    match action {
        WindowAction::TileLeftHalf => tile_window_left_half(hwnd),
        WindowAction::TileRightHalf => tile_window_right_half(hwnd),
        WindowAction::Center75Percent => center_window_75_percent(hwnd),
        WindowAction::Maximize => maximize_window(hwnd),
        WindowAction::Minimize => minimize_window(hwnd),
        WindowAction::ToggleTopmost => toggle_window_topmost(hwnd).map(|_| ()),
        WindowAction::Close => close_window(hwnd),
        WindowAction::ForceQuit => force_quit_window_process(hwnd),
        WindowAction::Focus => focus_specific_hwnd(hwnd),
    }
}

// ---------------------------------------------------------------------------
// Location-Free Native Wi-Fi Status (`Wlanapi`)
// ---------------------------------------------------------------------------

/// Wi-Fi adapter and active SSID status read from Native Wifi (`Wlanapi`) without location prompts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WifiStatus {
    pub has_adapter: bool,
    pub radio_on: bool,
    pub connected: bool,
    pub ssid: String,
    pub signal_percent: u8,
}

fn parse_dot11_ssid(bytes: &[u8], len: usize) -> String {
    let clamped = len.min(bytes.len());
    let slice = &bytes[..clamped];
    let trimmed = match slice.iter().position(|&b| b == 0) {
        Some(pos) => &slice[..pos],
        None => slice,
    };
    String::from_utf8_lossy(trimmed).trim().to_string()
}

#[derive(Default)]
struct CachedWlanClient {
    handle: Option<OwnedWlanHandle>,
    retry_after: Option<Instant>,
}

static WLAN_CLIENT_CACHE: OnceLock<Mutex<CachedWlanClient>> = OnceLock::new();

/// Queries Wi-Fi adapter state, connected SSID, and signal quality via Native Wifi (`Wlanapi`)
/// reusing a cached `WlanOpenHandle` session without invoking WinRT `WiFiAdapter` or requiring
/// Windows 11 desktop location permission.
pub fn query_wifi_status() -> WifiStatus {
    let mut status = WifiStatus::default();
    let cache = WLAN_CLIENT_CACHE.get_or_init(|| Mutex::new(CachedWlanClient::default()));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();

    if guard.handle.is_none() {
        if guard.retry_after.is_some_and(|until| now < until) {
            return status;
        }
        let mut negotiated_version = 0u32;
        let mut client_handle = HANDLE::default();
        let open_err =
            unsafe { WlanOpenHandle(2, None, &mut negotiated_version, &mut client_handle) };
        if open_err != ERROR_SUCCESS.0 || client_handle.is_invalid() || client_handle.0.is_null() {
            guard.retry_after = Some(now + Duration::from_secs(15));
            return status;
        }
        guard.retry_after = None;
        guard.handle = Some(OwnedWlanHandle(client_handle));
    }

    let mut iface_list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    let mut enum_err = {
        let Some(ref wlan) = guard.handle else {
            return status;
        };
        unsafe { WlanEnumInterfaces(wlan.0, None, &mut iface_list_ptr) }
    };
    if enum_err != ERROR_SUCCESS.0 {
        // Stale RPC handle (e.g. `wlansvc` restarted) — reopen once cleanly.
        guard.handle = None;
        let mut negotiated_version = 0u32;
        let mut client_handle = HANDLE::default();
        let open_err =
            unsafe { WlanOpenHandle(2, None, &mut negotiated_version, &mut client_handle) };
        if open_err != ERROR_SUCCESS.0 || client_handle.is_invalid() || client_handle.0.is_null() {
            guard.retry_after = Some(now + Duration::from_secs(15));
            return status;
        }
        guard.handle = Some(OwnedWlanHandle(client_handle));
        if let Some(ref wlan) = guard.handle {
            enum_err = unsafe { WlanEnumInterfaces(wlan.0, None, &mut iface_list_ptr) };
        }
    }
    if enum_err != ERROR_SUCCESS.0 || iface_list_ptr.is_null() {
        return status;
    }
    let _iface_guard = WlanMemoryGuard(iface_list_ptr);
    let Some(ref wlan) = guard.handle else {
        return status;
    };

    let ifaces = unsafe {
        let count = (*iface_list_ptr).dwNumberOfItems as usize;
        if count == 0 {
            return status;
        }
        status.has_adapter = true;
        std::slice::from_raw_parts((*iface_list_ptr).InterfaceInfo.as_ptr(), count)
    };

    for iface in ifaces {
        if iface.isState != wlan_interface_state_not_ready {
            status.radio_on = true;
        }
        if iface.isState == wlan_interface_state_connected {
            let mut data_size = 0u32;
            let mut conn_ptr: *mut c_void = std::ptr::null_mut();
            let mut opcode_type = WLAN_OPCODE_VALUE_TYPE::default();
            let qerr = unsafe {
                WlanQueryInterface(
                    wlan.0,
                    &iface.InterfaceGuid,
                    wlan_intf_opcode_current_connection,
                    None,
                    &mut data_size,
                    &mut conn_ptr,
                    Some(&mut opcode_type),
                )
            };
            if qerr == ERROR_SUCCESS.0
                && !conn_ptr.is_null()
                && (data_size as usize) >= size_of::<WLAN_CONNECTION_ATTRIBUTES>()
            {
                let _conn_guard = WlanMemoryGuard(conn_ptr.cast::<WLAN_CONNECTION_ATTRIBUTES>());
                let attr = unsafe { &*conn_ptr.cast::<WLAN_CONNECTION_ATTRIBUTES>() };
                let dot11 = &attr.wlanAssociationAttributes.dot11Ssid;
                let ssid = parse_dot11_ssid(&dot11.ucSSID, dot11.uSSIDLength as usize);
                let signal = attr.wlanAssociationAttributes.wlanSignalQuality.min(100) as u8;
                status.radio_on = true;
                status.connected = !ssid.is_empty();
                if status.connected {
                    status.ssid = ssid;
                    status.signal_percent = signal;
                    break;
                }
            }
        }
    }
    status
}

// ---------------------------------------------------------------------------
// Now Playing Media Status DTO (populated by `shell-app/os_services`)
// ---------------------------------------------------------------------------

/// Live Now Playing media session status DTO for Control Center.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaStatus {
    pub has_session: bool,
    pub title: String,
    pub artist: String,
    pub is_playing: bool,
    pub can_prev: bool,
    pub can_next: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn compute_tiled_rect_handles_halves_center_and_dwm_insets() {
        // 2560x1440 monitor with 28px top MenuBar AppBar -> work area (0, 28, 2560, 1440)
        let work = (0, 28, 2560, 1440);
        let insets = (7, 0, 7, 7);

        let left = compute_tiled_rect(work, TileMode::LeftHalf, insets);
        assert_eq!(left, (-7, 28, 1287, 1447));

        let right = compute_tiled_rect(work, TileMode::RightHalf, insets);
        assert_eq!(right, (1273, 28, 2567, 1447));

        let center = compute_tiled_rect(work, TileMode::Center75Percent, (0, 0, 0, 0));
        // 75% of 2560 = 1920 -> left = 320, right = 2240
        // 75% of 1412 = 1059 -> top = 28 + 176 = 204, bottom = 1263
        assert_eq!(center, (320, 204, 2240, 1263));
    }

    #[test]
    fn protected_system_processes_refuse_force_quit() {
        assert!(is_protected_system_process(Some(Path::new(
            r"C:\Windows\explorer.exe"
        ))));
        assert!(is_protected_system_process(Some(Path::new(
            r"C:\Windows\EXPLORER.EXE"
        ))));
        assert!(is_protected_system_process(Some(Path::new(
            r"C:\Windows\System32\dwm.exe"
        ))));
        assert!(!is_protected_system_process(Some(Path::new(
            r"C:\Windows\System32\notepad.exe"
        ))));

        let self_pid = unsafe { GetCurrentProcessId() };
        assert!(terminate_pid_safely(self_pid).is_err());
    }

    #[test]
    fn about_pc_summary_reads_real_hardware_cleanly() {
        let info = get_about_pc_summary();
        assert!(!info.os_name.is_empty());
        assert!(!info.os_build.is_empty());
        assert!(!info.cpu_name.is_empty());
        assert!(info.logical_cores >= 1);
        assert!(info.total_ram_gb > 0.5);
        assert!(!info.gpu_name.is_empty());
        assert!(info.ram_summary().ends_with(" GB"));
    }

    #[test]
    fn open_settings_uri_rejects_empty() {
        assert!(open_settings_uri("   ").is_err());
        assert!(open_path_safely(Path::new("   ")).is_err());
        assert!(reveal_in_explorer(Path::new("")).is_err());
        let _ = query_system_reduce_motion();
        let _ = PathBuf::from("ok");
    }

    #[test]
    fn should_use_parent_working_dir_only_for_direct_executables_and_scripts() {
        assert!(should_use_parent_working_dir(Path::new(r"C:\Apps\tool.exe")));
        assert!(should_use_parent_working_dir(Path::new(r"C:\Apps\tool.EXE")));
        assert!(should_use_parent_working_dir(Path::new(r"C:\Apps\run.bat")));
        assert!(should_use_parent_working_dir(Path::new(r"C:\Apps\run.cmd")));
        assert!(should_use_parent_working_dir(Path::new(r"C:\Apps\dos.com")));

        assert!(!should_use_parent_working_dir(Path::new(
            r"C:\StartMenu\Code.lnk"
        )));
        assert!(!should_use_parent_working_dir(Path::new(
            r"C:\StartMenu\Game.url"
        )));
        assert!(!should_use_parent_working_dir(Path::new(
            r"C:\StartMenu\ClickOnce.appref-ms"
        )));
        assert!(!should_use_parent_working_dir(Path::new(
            r"shell:AppsFolder\Microsoft.WindowsStore_8wekyb3d8bbwe!App"
        )));
        assert!(!should_use_parent_working_dir(Path::new("ms-settings:")));
    }

    #[test]
    fn assoc_query_and_ssid_decoding_handle_edge_cases() {
        assert!(has_file_association(Path::new("notes.txt")));
        assert!(has_file_association(Path::new("app.exe")));
        assert!(!has_file_association(Path::new(
            "unknown.rune_unassoc_test_ext_98765"
        )));
        assert!(!has_file_association(Path::new("Makefile_no_ext")));
        assert!(!has_file_association(Path::new("")));

        assert_eq!(parse_dot11_ssid(b"StudioWiFi\0\0", 12), "StudioWiFi");
        assert_eq!(parse_dot11_ssid(b"Office-5G", 9), "Office-5G");
        assert_eq!(parse_dot11_ssid(b"", 0), "");

        let _wifi = query_wifi_status();
    }

    #[test]
    fn reduce_transparency_resolver_honors_registry_and_high_contrast() {
        assert!(!resolve_reduce_transparency(None, false));
        assert!(!resolve_reduce_transparency(Some(1), false));
        assert!(resolve_reduce_transparency(Some(0), false));
        assert!(resolve_reduce_transparency(Some(1), true));
        assert!(resolve_reduce_transparency(None, true));
        assert!(resolve_reduce_transparency(Some(0), true));
        let _ = query_system_reduce_transparency();
    }

    #[test]
    fn windows_version_and_personalize_registry_readers_succeed() {
        let (major, _minor, build) = current_os_version();
        assert!(
            major >= 10 && build >= 10_240,
            "expected Windows 10/11 OS version, got ({major}, {_minor}, {build})"
        );
        let _apps_light = read_apps_use_light_theme();
        let _sys_light = read_system_uses_light_theme();
        let _transparency = read_enable_transparency();
    }

    #[test]
    fn system_window_animations_disabled_resolver_and_live_spi_queries() {
        assert!(!resolve_system_window_animations_disabled(false, true));
        assert!(resolve_system_window_animations_disabled(true, true));
        assert!(resolve_system_window_animations_disabled(false, false));
        assert!(resolve_system_window_animations_disabled(true, false));

        let min_anim = query_system_min_animate();
        let reduce_motion = query_system_reduce_motion();
        assert_eq!(
            query_system_window_animations_disabled(),
            resolve_system_window_animations_disabled(reduce_motion, min_anim)
        );
    }

    #[test]
    fn terminal_executable_resolver_prefers_windows_terminal_and_falls_back_cleanly() {
        let local_app = PathBuf::from(r"C:\Users\Tester\AppData\Local");
        let expected_wt = local_app
            .join("Microsoft")
            .join("WindowsApps")
            .join("wt.exe");

        // 1. Installed in %LOCALAPPDATA%\Microsoft\WindowsApps\wt.exe
        let resolved_lad = resolve_terminal_executable_with(Some(&local_app), None, |p| {
            p == expected_wt.as_path()
        });
        assert_eq!(resolved_lad, expected_wt.to_string_lossy());

        // 2. Installed on custom PATH directory
        let custom_dir = PathBuf::from(r"D:\Tools\Terminal");
        let custom_wt = custom_dir.join("wt.exe");
        let joined_path = std::env::join_paths([&custom_dir]).expect("join_paths");
        let resolved_path = resolve_terminal_executable_with(
            Some(&local_app),
            Some(joined_path.as_os_str()),
            |p| p == custom_wt.as_path(),
        );
        assert_eq!(resolved_path, custom_wt.to_string_lossy());

        // 3. Absent everywhere -> powershell.exe fallback
        let fallback = resolve_terminal_executable_with(
            Some(&local_app),
            Some(joined_path.as_os_str()),
            |_| false,
        );
        assert_eq!(fallback, "powershell.exe");

        // 4. Live resolver never returns empty string
        assert!(!resolve_terminal_executable().is_empty());
    }
}
