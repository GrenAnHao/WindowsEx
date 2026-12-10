//! Explorer-hosted system tray icons we deliberately re-surface (Bluetooth, Safely Remove
//! Hardware): GUID classification, localized tooltips, and the `ShellExecuteExW` fallback that
//! opens their native UI when the icon has no forwardable owner window.

use std::mem::size_of;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{SEE_MASK_DEFAULT, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetWindowThreadProcessId, HWND_MESSAGE, IsWindow, SW_SHOWNORMAL,
};
use windows::core::{HSTRING, PCWSTR, w};
use windows_registry::CURRENT_USER;

use crate::window_tracker::SystemLocale;
use crate::{ComGuard, Result, ShellWin32Error};

use super::super::enumerate::reg_read_dword;
use super::merge::normalized_guid_string;

/// Explorer-hosted Bluetooth system tray icon GUID (`bthprops.cpl`).
pub(in crate::tray) const EXPLORER_BLUETOOTH_TRAY_GUID: &str = "6da68f06-00f1-4e6e-8158-7f1ffd4f9db9";
/// Explorer-hosted Safely Remove Hardware (`hotplug.dll`) system tray icon GUID.
pub(in crate::tray) const EXPLORER_SAFELY_REMOVE_HARDWARE_GUID: &str = "7820ae78-23e3-4229-82c1-e41cb67d5b9c";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tray) enum ExplorerAllowlistedTrayGuid {
    Bluetooth,
    SafelyRemoveHardware,
}

#[inline]
pub(in crate::tray) fn classify_explorer_allowlisted_guid(guid_opt: Option<&str>) -> Option<ExplorerAllowlistedTrayGuid> {
    let norm = normalized_guid_string(guid_opt)?;
    if norm == EXPLORER_BLUETOOTH_TRAY_GUID {
        Some(ExplorerAllowlistedTrayGuid::Bluetooth)
    } else if norm == EXPLORER_SAFELY_REMOVE_HARDWARE_GUID {
        Some(ExplorerAllowlistedTrayGuid::SafelyRemoveHardware)
    } else {
        None
    }
}

#[inline]
pub(in crate::tray) fn default_tooltip_for_explorer_guid_locale(
    kind: ExplorerAllowlistedTrayGuid,
    locale: SystemLocale,
) -> &'static str {
    match (kind, locale) {
        (ExplorerAllowlistedTrayGuid::Bluetooth, SystemLocale::ZhCn) => "蓝牙",
        (ExplorerAllowlistedTrayGuid::Bluetooth, SystemLocale::ZhTw | SystemLocale::ZhHk) => "藍牙",
        (ExplorerAllowlistedTrayGuid::Bluetooth, SystemLocale::EnUs) => "Bluetooth",
        (ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, SystemLocale::ZhCn) => "安全删除硬件",
        (ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, SystemLocale::ZhTw) => "安全地移除硬體",
        (ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, SystemLocale::ZhHk) => "安全地移除硬件",
        (ExplorerAllowlistedTrayGuid::SafelyRemoveHardware, SystemLocale::EnUs) => "Safely Remove Hardware",
    }
}

#[cfg(test)]
#[inline]
pub(in crate::tray) fn default_tooltip_for_explorer_guid(kind: ExplorerAllowlistedTrayGuid, is_zh: bool) -> &'static str {
    let locale = if is_zh {
        SystemLocale::ZhCn
    } else {
        SystemLocale::EnUs
    };
    default_tooltip_for_explorer_guid_locale(kind, locale)
}

#[inline]
pub(in crate::tray) fn explorer_allowlisted_fallback_target(
    kind: ExplorerAllowlistedTrayGuid,
) -> (&'static str, Option<&'static str>) {
    match kind {
        ExplorerAllowlistedTrayGuid::Bluetooth => ("ms-settings:bluetooth", None),
        ExplorerAllowlistedTrayGuid::SafelyRemoveHardware => (
            "rundll32.exe",
            Some("shell32.dll,Control_RunDLL hotplug.dll"),
        ),
    }
}

/// Windows defaults `HKCU\Control Panel\Bluetooth\"Notification Area Icon"` to enabled (`1`) when
/// the value is absent; only an explicit `0` disables the Bluetooth notification icon.
#[inline]
pub(in crate::tray) fn is_bluetooth_notification_area_enabled_value(reg_value: Option<u32>) -> bool {
    reg_value != Some(0)
}

pub(in crate::tray) fn is_bluetooth_notification_area_enabled() -> bool {
    let val = CURRENT_USER
        .open(r"Control Panel\Bluetooth")
        .ok()
        .and_then(|key| reg_read_dword(&key, "Notification Area Icon"));
    is_bluetooth_notification_area_enabled_value(val)
}

pub(in crate::tray) fn find_bluetooth_notification_area_hwnd(explorer_pids: &[u32]) -> Option<HWND> {
    let check_hwnd = |h: HWND| -> Option<HWND> {
        if h.0.is_null() || !unsafe { IsWindow(Some(h)) }.as_bool() {
            return None;
        }
        if !explorer_pids.is_empty() {
            let mut pid: u32 = 0;
            unsafe {
                let _ = GetWindowThreadProcessId(h, Some(&mut pid));
            }
            if pid != 0 && !explorer_pids.contains(&pid) {
                return None;
            }
        }
        Some(h)
    };
    if let Ok(h) = unsafe { FindWindowW(w!("BluetoothNotificationAreaIconWindowClass"), PCWSTR::null()) }
        && let Some(valid) = check_hwnd(h)
    {
        return Some(valid);
    }
    if let Ok(h) = unsafe {
        FindWindowExW(
            Some(HWND_MESSAGE),
            None,
            w!("BluetoothNotificationAreaIconWindowClass"),
            PCWSTR::null(),
        )
    } && let Some(valid) = check_hwnd(h)
    {
        return Some(valid);
    }
    None
}

pub(in crate::tray) fn open_explorer_allowlisted_fallback(kind: ExplorerAllowlistedTrayGuid) -> Result<()> {
    let (file, params) = explorer_allowlisted_fallback_target(kind);
    let _com = ComGuard::init_sta();
    let wide_file = HSTRING::from(file);
    let wide_params = params.map(HSTRING::from);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_DEFAULT,
        lpVerb: w!("open"),
        lpFile: PCWSTR(wide_file.as_ptr()),
        lpParameters: wide_params
            .as_ref()
            .map(|p| PCWSTR(p.as_ptr()))
            .unwrap_or(PCWSTR::null()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut sei) }
        .map_err(|e| ShellWin32Error::win32("ShellExecuteExW(explorer allowlisted fallback)", e))?;
    Ok(())
}
