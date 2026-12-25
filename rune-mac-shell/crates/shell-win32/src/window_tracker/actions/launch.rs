//! De-elevated application launch helpers via Explorer `IShellDispatch2` COM delegation.

use std::mem::ManuallyDrop;
use std::path::Path;

use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CoCreateInstance, IDispatch, IServiceProvider,
};
use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_I4, VariantClear};
use windows::Win32::UI::Shell::{
    CSIDL_DESKTOP, IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows,
    SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{BSTR, Interface};

use crate::controls::LaunchResult;
use crate::{ComGuard, Result, ShellWin32Error};

use super::super::enumerate::DockAppEntry;

/// Launches a fresh instance / new window of `entry` respecting de-elevation rules when elevated.
pub fn launch_new_window(entry: &DockAppEntry) -> Result<()> {
    launch_new_window_with_result(entry).map(|_| ())
}

/// Launches a fresh instance / new window of `entry` respecting de-elevation rules when elevated,
/// returning the spawned child [`LaunchResult`] when available.
pub fn launch_new_window_with_result(entry: &DockAppEntry) -> Result<LaunchResult> {
    let target = crate::window_tracker::safe_dock_launch_path(
        &entry.app_id,
        entry.exe_path.as_deref(),
        entry.launch_path.as_deref(),
    )
    .ok_or_else(|| {
        ShellWin32Error::NotFound(format!("no launch_path or exe_path for {}", entry.title))
    })?;
    launch_path_deelevated_with_result(&target)
}

struct OwnedVariant(VARIANT);

impl OwnedVariant {
    fn from_i32(val: i32) -> Self {
        let mut var = VARIANT::default();
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_I4;
            inner.Anonymous.lVal = val;
        }
        Self(var)
    }

    fn from_bstr(val: &str) -> Self {
        let mut var = VARIANT::default();
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_BSTR;
            inner.Anonymous.bstrVal = ManuallyDrop::new(BSTR::from(val));
        }
        Self(var)
    }
}

impl Drop for OwnedVariant {
    fn drop(&mut self) {
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}

fn should_use_parent_working_dir(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::trim)
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("exe")
                || ext.eq_ignore_ascii_case("com")
                || ext.eq_ignore_ascii_case("bat")
                || ext.eq_ignore_ascii_case("cmd")
        })
}

fn launch_path_via_explorer_shell_dispatch(path: &Path) -> Result<()> {
    let _com = ComGuard::init_sta();
    let shell_windows: IShellWindows =
        unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }
            .map_err(|e| ShellWin32Error::win32("CoCreateInstance(ShellWindows)", e))?;
    let loc = OwnedVariant::from_i32(CSIDL_DESKTOP as i32);
    let empty = VARIANT::default();
    let mut desktop_hwnd: i32 = 0;
    let disp: IDispatch = unsafe {
        shell_windows.FindWindowSW(
            &loc.0,
            &empty,
            SWC_DESKTOP,
            &mut desktop_hwnd,
            SWFO_NEEDDISPATCH,
        )
    }
    .map_err(|e| ShellWin32Error::win32("IShellWindows::FindWindowSW", e))?;
    let sp: IServiceProvider = disp
        .cast()
        .map_err(|e| ShellWin32Error::win32("IDispatch::cast(IServiceProvider)", e))?;
    let browser: IShellBrowser = unsafe { sp.QueryService(&SID_STopLevelBrowser) }
        .map_err(|e| ShellWin32Error::win32("IServiceProvider::QueryService(IShellBrowser)", e))?;
    let view = unsafe { browser.QueryActiveShellView() }
        .map_err(|e| ShellWin32Error::win32("IShellBrowser::QueryActiveShellView", e))?;
    let folder_disp: IDispatch = unsafe { view.GetItemObject(SVGIO_BACKGROUND) }
        .map_err(|e| ShellWin32Error::win32("IShellView::GetItemObject(SVGIO_BACKGROUND)", e))?;
    let folder_view: IShellFolderViewDual = folder_disp
        .cast()
        .map_err(|e| ShellWin32Error::win32("IDispatch::cast(IShellFolderViewDual)", e))?;
    let app_disp = unsafe { folder_view.Application() }
        .map_err(|e| ShellWin32Error::win32("IShellFolderViewDual::Application", e))?;
    let shell_dispatch: IShellDispatch2 = app_disp
        .cast()
        .map_err(|e| ShellWin32Error::win32("IDispatch::cast(IShellDispatch2)", e))?;

    let file_bstr = BSTR::from(path.to_string_lossy().as_ref());
    let dir_var = if path.is_absolute() && should_use_parent_working_dir(path) && path.is_file() {
        path.parent()
            .filter(|d| d.is_dir())
            .map(|d| OwnedVariant::from_bstr(&d.to_string_lossy()))
            .unwrap_or_else(|| OwnedVariant(VARIANT::default()))
    } else {
        OwnedVariant(VARIANT::default())
    };
    let show_var = OwnedVariant::from_i32(SW_SHOWNORMAL.0);
    let op_default = VARIANT::default();
    if unsafe { shell_dispatch.ShellExecute(&file_bstr, &empty, &dir_var.0, &op_default, &show_var.0) }
        .is_ok()
    {
        return Ok(());
    }
    let op_open = OwnedVariant::from_bstr("open");
    unsafe { shell_dispatch.ShellExecute(&file_bstr, &empty, &dir_var.0, &op_open.0, &show_var.0) }
        .map_err(|e| ShellWin32Error::win32("IShellDispatch2::ShellExecute", e))
}

/// Launches `path` cleanly under standard Medium-IL user privileges.
///
/// When the shell process itself runs elevated, delegates execution through Explorer's desktop
/// `IShellDispatch2::ShellExecute` COM interface so launched apps never inherit unintended Admin
/// elevation; falls back safely to [`crate::controls::open_path_safely`] if Explorer COM is
/// unavailable or when running non-elevated.
pub fn launch_path_deelevated(path: &Path) -> Result<()> {
    launch_path_deelevated_with_result(path).map(|_| ())
}

/// Launches `path` cleanly under standard Medium-IL user privileges and returns the spawned
/// [`LaunchResult`] (with `pid` extracted via `SEE_MASK_NOCLOSEPROCESS` on the non-elevated
/// direct `ShellExecuteExW` path, which NEVER routes through `explorer.exe`).
pub fn launch_path_deelevated_with_result(path: &Path) -> Result<LaunchResult> {
    if crate::raii::is_current_process_elevated() {
        match launch_path_via_explorer_shell_dispatch(path) {
            Ok(()) => return Ok(LaunchResult { pid: None }),
            Err(err) => {
                crate::logger::log_warn(format!(
                    "de-elevated Explorer ShellExecute failed for '{}': {err}; falling back to open_path_safely_with_result",
                    path.display()
                ));
            }
        }
    }
    crate::controls::open_path_safely_with_result(path)
}
