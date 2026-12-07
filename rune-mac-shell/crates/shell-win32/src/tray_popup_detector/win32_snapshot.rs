use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
};
use windows::core::BOOL;

use crate::utf16_slice_to_string;
use crate::window_tracker::ScreenRectPx;

use super::detector::TopLevelWindowInfo;

/// Thin Win32 top-level window snapshot collector feeding [`super::detector::ExternalTrayPopupDetector`].
///
/// Enumerates live visible non-minimized external top-level windows belonging to `owner_pid`,
/// `tree_pids`, `GW_OWNER == owner_hwnd`, or the native `#32768` menu class, excluding windows
/// owned by our own process.
pub fn snapshot_tray_top_level_windows(
    owner_pid: u32,
    owner_hwnd: isize,
    tree_pids: &HashSet<u32>,
) -> Vec<TopLevelWindowInfo> {
    struct EnumCtx<'a> {
        owner_pid: u32,
        owner_hwnd: isize,
        tree_pids: &'a HashSet<u32>,
        self_pid: u32,
        out: Vec<TopLevelWindowInfo>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx<'_>) };
        if hwnd.0.is_null() {
            return BOOL(1);
        }
        let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        if !is_visible || unsafe { IsIconic(hwnd) }.as_bool() {
            return BOOL(1);
        }

        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || pid == ctx.self_pid {
            return BOOL(1);
        }

        let pid_match = (ctx.owner_pid != 0 && pid == ctx.owner_pid) || ctx.tree_pids.contains(&pid);
        let win_owner_hwnd = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| h.0 as isize)
            .unwrap_or(0);
        let owner_match = ctx.owner_hwnd != 0 && win_owner_hwnd == ctx.owner_hwnd;

        let mut class_buf = [0u16; 64];
        let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
        let is_menu_class = if class_len > 0 {
            utf16_slice_to_string(&class_buf[..class_len as usize]) == "#32768"
        } else {
            false
        };

        if !pid_match && !owner_match && !is_menu_class {
            return BOOL(1);
        }

        let mut rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL(1);
        }

        let mut cloaked: u32 = 0;
        let _ = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                size_of::<u32>() as u32,
            )
        };

        let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;

        ctx.out.push(TopLevelWindowInfo {
            hwnd: hwnd.0 as isize,
            pid,
            owner_hwnd: win_owner_hwnd,
            rect: ScreenRectPx::new(rc.left, rc.top, rc.right, rc.bottom),
            style,
            ex_style,
            is_visible,
            cloaked,
            is_menu_class,
        });
        BOOL(1)
    }

    let mut ctx = EnumCtx {
        owner_pid,
        owner_hwnd,
        tree_pids,
        self_pid: unsafe { GetCurrentProcessId() },
        out: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut EnumCtx<'_> as isize));
    }
    ctx.out
}
