//! Genie click-through / non-activating Win32 window class and Z-order resolution.

use std::sync::Once;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT, ValidateRect};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GWL_EXSTYLE, GetWindowLongPtrW, HTTRANSPARENT, HWND_TOPMOST, IsWindow,
    MA_NOACTIVATE, RegisterClassW, WINDOW_EX_STYLE, WM_DPICHANGED, WM_MOUSEACTIVATE, WM_MOVE,
    WM_NCHITTEST, WM_PAINT, WM_SIZE, WM_WINDOWPOSCHANGED, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT,
};
use windows_core::w;

/// Extended window styles of the Genie overlay HWND — the click-through / never-activate contract
/// that lets the user interact with the real (restored) window the instant the Genie reaches
/// `t = 1.0`, even while the opaque acrylic cover is still held for `300 ms`:
/// - `WS_EX_LAYERED` + `WS_EX_TRANSPARENT`: every mouse click / wheel passes straight through
///   to the window underneath (zero interaction blocking during `HandoffHold`);
/// - `WS_EX_NOACTIVATE`: the cover never steals foreground focus from the restored window;
/// - `WS_EX_TOOLWINDOW` + `WS_EX_TOPMOST`: no taskbar button, always above the target;
/// - `WS_EX_NOREDIRECTIONBITMAP`: DirectComposition swapchain presentation.
pub const GENIE_OVERLAY_EX_STYLE_BITS: u32 = WS_EX_NOREDIRECTIONBITMAP.0
    | WS_EX_LAYERED.0
    | WS_EX_TRANSPARENT.0
    | WS_EX_TOOLWINDOW.0
    | WS_EX_TOPMOST.0
    | WS_EX_NOACTIVATE.0;

/// [`GENIE_OVERLAY_EX_STYLE_BITS`] as a typed `WINDOW_EX_STYLE` for `CreateWindowExW`.
#[inline]
pub fn genie_overlay_ex_style() -> WINDOW_EX_STYLE {
    WINDOW_EX_STYLE(GENIE_OVERLAY_EX_STYLE_BITS)
}

unsafe extern "system" fn genie_overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_PAINT => {
            // SAFETY: Validate the update region (suppressing `WM_ERASEBKGND`) and pair
            // `BeginPaint`/`EndPaint` to clear Windows' internal `QS_PAINT` flag on hidden /
            // `WS_EX_NOREDIRECTIONBITMAP` overlays so `PeekMessageW` never spins at 100% CPU.
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DPICHANGED | WM_WINDOWPOSCHANGED | WM_SIZE | WM_MOVE
            if crate::hit_test::is_repositioning_hwnd(hwnd.0 as isize) =>
        {
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }))
    .unwrap_or(LRESULT(0))
}

pub(super) fn ensure_genie_window_class(hinst: HINSTANCE) {
    static CLASS_ONCE: Once = Once::new();
    CLASS_ONCE.call_once(|| {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(genie_overlay_wnd_proc),
            hInstance: hinst,
            lpszClassName: w!("RuneMacShellGenieGpu"),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }
    });
}

pub(super) fn resolve_overlay_z_after(insert_after_hwnd: isize) -> HWND {
    if insert_after_hwnd != 0 {
        let candidate = HWND(insert_after_hwnd as *mut _);
        let is_topmost = unsafe {
            IsWindow(Some(candidate)).as_bool()
                && (GetWindowLongPtrW(candidate, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0
        };
        if is_topmost {
            candidate
        } else {
            HWND_TOPMOST
        }
    } else {
        HWND_TOPMOST
    }
}
