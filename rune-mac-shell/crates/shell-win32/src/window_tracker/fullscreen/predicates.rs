//! Pure fullscreen geometry, Aero Snap, and exclusion predicates.

use std::path::Path;

use windows::Win32::UI::WindowsAndMessaging::{
    WS_CAPTION, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_THICKFRAME,
};

use super::super::enumerate::is_shell_desktop_or_taskbar_class;

/// Pure rectangle helper returning `true` when `win_rc` `(left, top, right, bottom)` covers
/// the entire monitor rectangle `mon_rc` `(left, top, right, bottom)`.
pub fn rect_covers_monitor(
    win_rc: (i32, i32, i32, i32),
    mon_rc: (i32, i32, i32, i32),
) -> bool {
    rect_covers_monitor_with_tolerance(win_rc, mon_rc, 0)
}

/// Pure rectangle helper returning `true` when `win_rc` covers `mon_rc` within `±tol_px` DPI
/// rounding tolerance along each edge (`win.left <= mon.left + tol`, etc.).
#[inline]
pub fn rect_covers_monitor_with_tolerance(
    win_rc: (i32, i32, i32, i32),
    mon_rc: (i32, i32, i32, i32),
    tol_px: i32,
) -> bool {
    let tol = tol_px.max(0);
    mon_rc.2 > mon_rc.0
        && mon_rc.3 > mon_rc.1
        && win_rc.0 <= mon_rc.0.saturating_add(tol)
        && win_rc.1 <= mon_rc.1.saturating_add(tol)
        && win_rc.2 >= mon_rc.2.saturating_sub(tol)
        && win_rc.3 >= mon_rc.3.saturating_sub(tol)
}

/// Pure helper detecting Win11 Aero Snap / half-screen windows flush against `work_rc.bottom`
/// (`|win.bottom - work.bottom| <= 2 px` and `win_width >= work_width * 0.45`).
#[inline]
pub fn is_bottom_aero_snap_rect(
    win_rc: (i32, i32, i32, i32),
    work_rc: (i32, i32, i32, i32),
) -> bool {
    let work_w = work_rc.2 - work_rc.0;
    let work_h = work_rc.3 - work_rc.1;
    let win_w = win_rc.2 - win_rc.0;
    let win_h = win_rc.3 - win_rc.1;
    if work_w <= 0 || work_h <= 0 || win_w <= 0 || win_h < 64 {
        return false;
    }
    (win_rc.3 - work_rc.3).abs() <= 2 && f64::from(win_w) >= f64::from(work_w) * 0.45
}

pub(crate) fn is_wallpaper_engine_or_lively_exe(exe_name: &str) -> bool {
    let file_lower = Path::new(exe_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(exe_name)
        .trim()
        .to_ascii_lowercase();
    matches!(
        file_lower.as_str(),
        "wallpaper32.exe"
            | "wallpaper64.exe"
            | "webwallpaper32.exe"
            | "lively.exe"
            | "livelywpf.exe"
            | "lively.cefsharp.exe"
    )
}

/// Returns `true` when `exe_name` matches a known interactive screenshot tool executable.
pub fn is_known_screenshot_tool_exe(exe_name: &str) -> bool {
    let file_lower = Path::new(exe_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(exe_name)
        .trim()
        .to_ascii_lowercase();
    matches!(
        file_lower.as_str(),
        "screenclippinghost.exe"
            | "snippingtool.exe"
            | "sharex.exe"
            | "pixpin.exe"
            | "snipaste.exe"
            | "lightshot.exe"
            | "greenshot.exe"
            | "snow_shot.exe"
            | "snowshot.exe"
            | "snow-shot.exe"
            | "fscapture.exe"
            | "flameshot.exe"
            | "picpick.exe"
            | "snip.exe"
            | "screentogif.exe"
            | "qqscreenshot.exe"
            | "txscreenshot.exe"
            | "wechatscreenshot.exe"
    )
}

/// Returns `true` when `exe_name` matches a screenshot, screen-recording, or floating overlay
/// utility whose control bars must stay visible and uncloaked.
pub fn is_screenshot_or_overlay_exe(exe_name: &str) -> bool {
    let file_lower = Path::new(exe_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(exe_name)
        .trim()
        .to_ascii_lowercase();
    is_known_screenshot_tool_exe(&file_lower)
        || matches!(
            file_lower.as_str(),
            "everythingtoolbar.exe"
                | "obs64.exe"
                | "obs32.exe"
                | "bandicam.exe"
                | "evcapture.exe"
                | "captura.exe"
                | "licecap.exe"
                | "ocam.exe"
                | "camtasia.exe"
        )
        || file_lower.starts_with("powertoys.")
}

/// Transient startup-frame-0 guard: returns `true` ONLY when a monitor's `rcWork` has NOT
/// yet deducted the top MenuBar (`work_top <= mon_top + 1`) AND the window is a standard
/// Win11 maximized window (`is_zoomed && (style & WS_CAPTION) != 0` with either classic DWM
/// top border overhang `raw.top <= mon_top - 4` or resizable `WS_THICKFRAME` frame such as
/// WinUI 3 / UWP / custom-titlebar apps).
///
/// Once the monitor's work area has deducted the top MenuBar (`work_top >= mon_top + menubar_px - 2`
/// or `work_top > mon_top + 1`), regular maximized windows stop at `work_top` and NEVER cover
/// `mon_top`; this function returns `false` unconditionally so ANY window covering `rcMonitor`
/// (`±1 px`)—regardless of whether it retains `WS_CAPTION` or `IsZoomed == true` (such as a
/// maximized browser, File Explorer, Electron app, or media player pressing `F11`)—is 100%
/// classified as `TrueFullscreen`.
#[inline]
pub const fn is_transient_unreserved_maximized_window(
    mon_top: i32,
    work_top: i32,
    menubar_px: i32,
    is_zoomed: bool,
    raw_window_rect: Option<(i32, i32, i32, i32)>,
    style: u32,
) -> bool {
    let eff_menubar = if menubar_px > 2 { menubar_px } else { 28 };
    if work_top >= mon_top.saturating_add(eff_menubar).saturating_sub(2)
        || work_top > mon_top.saturating_add(1)
    {
        return false;
    }
    let raw_overhangs_top = match raw_window_rect {
        Some(raw) => raw.1 <= mon_top.saturating_sub(4),
        None => false,
    };
    let has_resizable_caption = (style & WS_CAPTION.0) != 0 && (style & WS_THICKFRAME.0) != 0;
    is_zoomed && (style & WS_CAPTION.0) != 0 && (raw_overhangs_top || has_resizable_caption)
}

/// Evaluates the exact `TrueFullscreen` geometry predicate on a monitor for an already
/// Gate 1–4 eligible top-level window (`is_visible && !is_iconic && cloaked == 0`, non-desktop,
/// non-transparent/tool):
/// 1) `d3d_fullscreen_on_monitor` (`QUNS_RUNNING_D3D_FULL_SCREEN` on foreground monitor), OR
/// 2) `ext_rect` (`DWMWA_EXTENDED_FRAME_BOUNDS`) covers `monitor_rect` within `±1 px` AND is not
///    excluded by [`is_transient_unreserved_maximized_window`].
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn is_true_fullscreen_window_on_monitor(
    d3d_fullscreen_on_monitor: bool,
    ext_rect: (i32, i32, i32, i32),
    raw_window_rect: Option<(i32, i32, i32, i32)>,
    monitor_rect: (i32, i32, i32, i32),
    work_top: i32,
    menubar_px: i32,
    is_zoomed: bool,
    style: u32,
) -> bool {
    if d3d_fullscreen_on_monitor {
        return true;
    }
    if is_transient_unreserved_maximized_window(
        monitor_rect.1,
        work_top,
        menubar_px,
        is_zoomed,
        raw_window_rect,
        style,
    ) {
        return false;
    }
    rect_covers_monitor_with_tolerance(ext_rect, monitor_rect, 1)
}

/// Evaluates whether a window qualifies as a genuine fullscreen experience across all exclusion
/// gates (`is_shell_desktop_or_taskbar_class`, wallpaper/screenshot overlays, `WS_EX_TRANSPARENT`,
/// `WS_EX_TOOLWINDOW`, `(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW)`, non-fullscreen `WS_CAPTION` bits,
/// and `rect_covers_monitor_with_tolerance(_, _, 1)`).
pub fn is_fullscreen_window_candidate(
    class_name: &str,
    exe_name: &str,
    style: u32,
    ex_style: u32,
    window_rect: (i32, i32, i32, i32),
    monitor_rect: (i32, i32, i32, i32),
) -> bool {
    if is_shell_desktop_or_taskbar_class(class_name) {
        return false;
    }
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 || (ex_style & WS_EX_TRANSPARENT.0) != 0 {
        return false;
    }
    if (style & WS_CAPTION.0) != 0 {
        return false;
    }
    if is_screenshot_or_overlay_exe(exe_name) || is_wallpaper_engine_or_lively_exe(exe_name) {
        return false;
    }
    rect_covers_monitor_with_tolerance(window_rect, monitor_rect, 1)
}
