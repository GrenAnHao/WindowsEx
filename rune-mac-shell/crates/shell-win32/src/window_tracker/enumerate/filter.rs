//! Pure and Win32-backed taskbar and MenuBar foreground window eligibility filters.

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GWL_EXSTYLE, GetAncestor, GetClientRect, GetPropW, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE,
};
use windows::core::w;

use super::live_windows::{read_dwm_cloaked, read_window_class};

/// Inputs to [`is_taskbar_eligible_window`] for pure, testable taskbar window filtering.
#[derive(Debug, Clone, Copy)]
pub struct WindowFilterInput<'a> {
    pub is_visible: bool,
    pub has_owner: bool,
    pub ex_style: u32,
    pub cloaked: u32,
    pub is_own_process: bool,
    pub class_name: &'a str,
}

/// Returns `true` when `hwnd` is an empty UWP/immersive shell host frame
/// (`ApplicationFrameWindow` or `Windows.UI.Core.CoreWindow`) lacking `WS_EX_WINDOWEDGE`.
#[inline]
pub fn is_empty_immersive_shell_host(class_name: &str, ex_style: u32) -> bool {
    matches!(
        class_name,
        "ApplicationFrameWindow" | "Windows.UI.Core.CoreWindow"
    ) && (ex_style & WS_EX_WINDOWEDGE.0) == 0
}

/// Returns `true` when Win32 marked `hwnd` with the `ITaskList_Deleted` window property (closing
/// or transitioning to background), matching ManagedShell's ghost-window exclusion rule.
#[inline]
pub fn has_tasklist_deleted_prop(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    !unsafe { GetPropW(h, w!("ITaskList_Deleted")) }.is_invalid()
}

/// Evaluates the exact Windows Taskbar visibility rules for a top-level window:
/// - Must be visible (`IsWindowVisible`)
/// - Must not belong to our own process
/// - Must not be DWM-cloaked (`DWMWA_CLOAKED != 0`, filters background UWP frames)
/// - Must not be `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, `Progman`, or `WorkerW`
/// - Must not be an empty UWP shell host (`ApplicationFrameWindow` / `CoreWindow` without `WS_EX_WINDOWEDGE`)
/// - Must not have `WS_EX_TOOLWINDOW`
/// - Must not have `WS_EX_NOACTIVATE` unless `WS_EX_APPWINDOW` is also set
/// - Must not have an owner (`GetWindow(GW_OWNER) != 0`) unless `WS_EX_APPWINDOW` is set
pub fn is_taskbar_eligible_window(input: &WindowFilterInput<'_>) -> bool {
    if !input.is_visible || input.is_own_process || input.cloaked != 0 {
        return false;
    }

    if matches!(
        input.class_name,
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW"
    ) {
        return false;
    }

    if is_empty_immersive_shell_host(input.class_name, input.ex_style) {
        return false;
    }

    let is_app_window = (input.ex_style & WS_EX_APPWINDOW.0) != 0;
    let is_tool_window = (input.ex_style & WS_EX_TOOLWINDOW.0) != 0;
    let is_no_activate = (input.ex_style & WS_EX_NOACTIVATE.0) != 0;

    if is_tool_window {
        return false;
    }
    if is_no_activate && !is_app_window {
        return false;
    }
    if input.has_owner && !is_app_window {
        return false;
    }

    true
}

/// Evaluates [`is_taskbar_eligible_window`] together with ManagedShell's `ITaskList_Deleted`
/// window-property exclusion so closing/detaching ghost windows are rejected deterministically.
#[inline]
pub fn is_taskbar_eligible_window_with_props(
    input: &WindowFilterInput<'_>,
    has_tasklist_deleted: bool,
) -> bool {
    !has_tasklist_deleted && is_taskbar_eligible_window(input)
}

/// Returns `true` when `class_name` is a native Windows desktop wallpaper, taskbar, Aero Snap /
/// Task View preview, or XAML shell overlay surface that must never be treated as a manageable
/// user foreground application or screenshot capture overlay.
pub fn is_shell_desktop_or_taskbar_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Progman"
            | "WorkerW"
            | "SHELLDLL_DefView"
            | "SysListView32"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "XamlExplorerHostIslandWindow"
            | "PhantomWindow"
            | "ForegroundStaging"
            | "MultitaskingViewFrame"
            | "EdgeUiInputTopWndClass"
            | "EdgeUiInputWndClass"
            | "Shell_LightDismissOverlay"
            | "ApplicationManager_DesktopShellWindow"
    )
}

/// Pure Win32 window attributes evaluated by [`is_eligible_foreground_menubar_window`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForegroundWindowProps<'a> {
    pub is_valid_window: bool,
    pub is_visible: bool,
    pub is_iconic: bool,
    pub cloaked: u32,
    pub ex_style: u32,
    pub client_width: i32,
    pub client_height: i32,
    pub window_width: i32,
    pub window_height: i32,
    pub is_own_process: bool,
    pub class_name: &'a str,
}

/// Pure, unit-testable eligibility rule determining whether a foreground window represents a real,
/// visible user application for the Top MenuBar and `Window` menu actions.
///
/// Rejects:
/// - null / invalid windows, invisible windows (`!IsWindowVisible`), minimized windows (`IsIconic`)
/// - DWM-cloaked windows (`DWMWA_CLOAKED != 0`, e.g. suspended UWP or other-virtual-desktop frames)
/// - our own shell process windows and Windows shell/desktop/taskbar classes
///   (`Progman`, `WorkerW`, `SHELLDLL_DefView`, `SysListView32`, `Shell_TrayWnd`, etc.)
/// - tool windows (`WS_EX_TOOLWINDOW`), non-activating helper/hotkey windows (`WS_EX_NOACTIVATE`),
///   and click-through transparent overlays (`WS_EX_TRANSPARENT`)
/// - zero-area client or window rectangles (`client_width <= 0 || client_height <= 0 ||
///   window_width <= 0 || window_height <= 0`, e.g. `Snow_shot` background hotkey/tray host)
pub fn is_eligible_foreground_menubar_window(props: &ForegroundWindowProps<'_>) -> bool {
    if !props.is_valid_window
        || !props.is_visible
        || props.is_iconic
        || props.cloaked != 0
        || props.is_own_process
    {
        return false;
    }

    if is_shell_desktop_or_taskbar_class(props.class_name) {
        return false;
    }

    let is_tool_window = (props.ex_style & WS_EX_TOOLWINDOW.0) != 0;
    let is_no_activate = (props.ex_style & WS_EX_NOACTIVATE.0) != 0;
    let is_transparent = (props.ex_style & WS_EX_TRANSPARENT.0) != 0;
    if is_tool_window || is_no_activate || is_transparent {
        return false;
    }

    if props.client_width <= 0
        || props.client_height <= 0
        || props.window_width <= 0
        || props.window_height <= 0
    {
        return false;
    }

    true
}

/// Returns `true` when `hwnd` is a live, visible, non-minimized, non-cloaked, non-zero-area
/// user application window outside our own process and NOT a shell desktop/taskbar surface,
/// tool window, or background helper host (such as `Snow_shot`).
pub fn is_manageable_foreground_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    let is_valid_window = unsafe { IsWindow(Some(h)) }.as_bool();
    if !is_valid_window {
        return false;
    }
    let is_visible = unsafe { IsWindowVisible(h) }.as_bool();
    let is_iconic = unsafe { IsIconic(h) }.as_bool();
    let cloaked = read_dwm_cloaked(h);
    let ex_style = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32;

    let mut client_rc = RECT::default();
    let (client_width, client_height) = if unsafe { GetClientRect(h, &mut client_rc) }.is_ok() {
        (
            client_rc.right.saturating_sub(client_rc.left),
            client_rc.bottom.saturating_sub(client_rc.top),
        )
    } else {
        (0, 0)
    };

    let mut win_rc = RECT::default();
    let (window_width, window_height) = if unsafe { GetWindowRect(h, &mut win_rc) }.is_ok() {
        (
            win_rc.right.saturating_sub(win_rc.left),
            win_rc.bottom.saturating_sub(win_rc.top),
        )
    } else {
        (0, 0)
    };

    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(h, Some(&mut pid));
    }
    if pid == 0 {
        return false;
    }
    let self_pid = unsafe { GetCurrentProcessId() };
    let is_own_process = pid == self_pid;
    let class_name = read_window_class(h);

    let props = ForegroundWindowProps {
        is_valid_window,
        is_visible,
        is_iconic,
        cloaked,
        ex_style,
        client_width,
        client_height,
        window_width,
        window_height,
        is_own_process,
        class_name: class_name.as_str(),
    };
    if !is_eligible_foreground_menubar_window(&props) {
        return false;
    }

    // Defensive check: if `h` is nested under a shell/desktop root or our own process, reject it.
    let root = unsafe { GetAncestor(h, GA_ROOT) };
    if !root.0.is_null() && root != h {
        let mut root_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(root, Some(&mut root_pid));
        }
        if root_pid == self_pid {
            return false;
        }
        let root_class = read_window_class(root);
        if is_shell_desktop_or_taskbar_class(root_class.as_str()) {
            return false;
        }
        let root_ex = unsafe { GetWindowLongPtrW(root, GWL_EXSTYLE) } as u32;
        if (root_ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0)) != 0 {
            return false;
        }
    }

    true
}
