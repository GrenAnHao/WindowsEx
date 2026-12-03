//! Win32 Genie minimize capture hook (`WH_MOUSE_LL` -> `SendMessageTimeoutW(WM_NCHITTEST)`),
//! `PrintWindow` BGRA snapshot capture with bounded WIC PNG disk cache, and reversible
//! `SPI_SETANIMATION` suppression backed by [`crate::explorer_guard::emergency_restore_all`].

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateDIBSection, DIB_RGB_COLORS, GdiFlush,
    GetMonitorInfoW, HALFTONE, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, SRCCOPY, SetBrushOrgEx, SetStretchBltMode, StretchBlt,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, CHILDID_SELF, CallNextHookEx, DispatchMessageW, EVENT_SYSTEM_MINIMIZESTART,
    GA_ROOT, GW_HWNDNEXT, GWL_EXSTYLE, GetAncestor, GetForegroundWindow, GetMessageW,
    GetSystemMetrics, GetTopWindow, GetWindow, GetWindowLongPtrW, GetWindowPlacement,
    GetWindowRect, GetWindowThreadProcessId, HHOOK, HTMINBUTTON, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, MSG, MSLLHOOKSTRUCT, OBJID_WINDOW, PostThreadMessageW,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SMTO_ABORTIFHUNG,
    SPI_GETANIMATION, SPI_SETANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW,
    SetWindowsHookExW, SystemParametersInfoW, UnhookWindowsHookEx, WH_MOUSE_LL, WINDOWPLACEMENT,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_NCHITTEST,
    WM_QUIT, WPF_RESTORETOMAXIMIZED, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WindowFromPoint,
};

use crate::explorer_guard::{find_desktop_listview_hwnd, find_explorer_primary_tray_hwnd};
pub use crate::genie_guards::{
    MinAnimateGuard, MinAnimateOps, MinAnimateState, MinAnimateSuppressor, Win32MinAnimateOps,
};
use crate::raii::{OwnedCompatDc, OwnedHBitmap, OwnedScreenDc, SelectedGdiObject};
use crate::tray::{decode_png_bytes_wic, encode_rgba_png_wic};
use crate::window_tracker::is_shell_desktop_or_taskbar_class;
use crate::{Result, ShellWin32Error, utf16_slice_to_string};

const MAX_SNAP_WIDTH_PX: u32 = 1280;
const DEFAULT_CACHE_MAX_ENTRIES: usize = 8;
const DEFAULT_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_DISK_CACHE_FILES: usize = 32;
const NCHITTEST_TIMEOUT_MS: u32 = 35;

static SYSTEM_MIN_ANIM_SUPPRESSED: AtomicBool = AtomicBool::new(false);
static SYSTEM_MIN_ANIM_PREVIOUS: AtomicI32 = AtomicI32::new(0);

type GenieHookDispatchSlot = (SyncSender<HookMouseEvent>, Arc<AtomicBool>);

static GENIE_HOOK_TX: OnceLock<std::sync::Mutex<Option<GenieHookDispatchSlot>>> = OnceLock::new();

fn hook_tx_slot() -> &'static std::sync::Mutex<Option<GenieHookDispatchSlot>> {
    GENIE_HOOK_TX.get_or_init(|| std::sync::Mutex::new(None))
}

#[derive(Debug, Clone, Copy)]
enum HookMouseEvent {
    Down(i32, i32),
    Up(i32, i32),
    WinEventMinimizeStart(isize),
    Shutdown,
}

/// Returns `true` while [`suppress_system_minimize_animation`] holds an active suppression of a
/// previously non-zero `ANIMATIONINFO.iMinAnimate`.
#[inline]
pub(crate) fn is_legacy_min_animate_suppressed() -> bool {
    SYSTEM_MIN_ANIM_SUPPRESSED.load(Ordering::Acquire)
}

/// Suppresses Windows' built-in zoom-rect minimize animation (`SPI_SETANIMATION`) silently
/// (`SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)`, zero broadcast, zero registry write), storing the
/// prior non-zero state for restoration.
///
/// **Zero-side-effect invariant:** When OS `ANIMATIONINFO.iMinAnimate` is already `0` (or the
/// `SPI_GETANIMATION` query fails), this degrades to a 100% no-op — issuing zero `SPI_SETANIMATION`
/// calls and never mutating `iMinAnimate` back to `1` on [`restore_system_minimize_animation`].
pub fn suppress_system_minimize_animation() {
    if SYSTEM_MIN_ANIM_SUPPRESSED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let mut ai = ANIMATIONINFO {
        cbSize: size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: 0,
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
    if !ok || ai.iMinAnimate == 0 {
        SYSTEM_MIN_ANIM_PREVIOUS.store(0, Ordering::Release);
        SYSTEM_MIN_ANIM_SUPPRESSED.store(false, Ordering::Release);
        return;
    }
    SYSTEM_MIN_ANIM_PREVIOUS.store(ai.iMinAnimate, Ordering::Release);
    ai.iMinAnimate = 0;
    let updated = unsafe {
        SystemParametersInfoW(
            SPI_SETANIMATION,
            ai.cbSize,
            Some((&mut ai as *mut ANIMATIONINFO).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if !updated {
        SYSTEM_MIN_ANIM_PREVIOUS.store(0, Ordering::Release);
        SYSTEM_MIN_ANIM_SUPPRESSED.store(false, Ordering::Release);
    }
}

/// Idempotently restores Windows' `SPI_SETANIMATION` state saved before
/// [`suppress_system_minimize_animation`], strictly as a silent no-op if the original value was
/// `0` or never modified. Always invoked from [`crate::explorer_guard::emergency_restore_all`].
pub fn restore_system_minimize_animation() {
    if !SYSTEM_MIN_ANIM_SUPPRESSED.swap(false, Ordering::AcqRel) {
        return;
    }
    let prev = SYSTEM_MIN_ANIM_PREVIOUS.swap(0, Ordering::AcqRel);
    if prev == 0 {
        return;
    }
    let mut ai = ANIMATIONINFO {
        cbSize: size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: prev,
    };
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_SETANIMATION,
            ai.cbSize,
            Some((&mut ai as *mut ANIMATIONINFO).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
}

/// Captured premultiplied/opaque `BGRA` pixels and physical screen bounds of a target window.
#[derive(Debug, Clone)]
pub struct WindowBgraSnapshot {
    pub bgra: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub x_px: i32,
    pub y_px: i32,
    pub w_px: i32,
    pub h_px: i32,
    pub pid: u32,
    pub is_maximized: bool,
    pub seq: u64,
}

/// Converts BGRA8 bytes in-place or out-of-place to RGBA8 (for WIC PNG encoding).
pub fn bgra_to_rgba_bytes(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = bgra.to_vec();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    rgba
}

/// Converts RGBA8 bytes to BGRA8 with opaque alpha (`255`) for D3D11 Genie upload.
pub fn rgba_to_bgra_opaque(rgba: &[u8]) -> Vec<u8> {
    let mut bgra = rgba.to_vec();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
    bgra
}

/// Downscales an opaque BGRA8 [`WindowBgraSnapshot`] into a straight-alpha opaque RGBA8 thumbnail
/// fitting strictly within `max_w x max_h` pixels while preserving exact original aspect ratio.
///
/// Uses box area averaging (zero GDI allocations) so Window Fan cards (`<= 220x140 px`) stay crisp
/// without aliasing shimmer. Never upscales snapshots already smaller than `max_w x max_h`.
pub fn downscale_bgra_to_rgba_thumbnail(
    snap: &WindowBgraSnapshot,
    max_w: u32,
    max_h: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    let expected = (snap.width as usize)
        .checked_mul(snap.height as usize)
        .and_then(|px| px.checked_mul(4))?;
    if snap.width == 0 || snap.height == 0 || max_w == 0 || max_h == 0 || snap.bgra.len() != expected
    {
        return None;
    }

    let (dst_w, dst_h) = if snap.width <= max_w && snap.height <= max_h {
        (snap.width, snap.height)
    } else {
        let scale = (max_w as f32 / snap.width as f32).min(max_h as f32 / snap.height as f32);
        let w = ((snap.width as f32 * scale).round() as u32).clamp(1, max_w);
        let h = ((snap.height as f32 * scale).round() as u32).clamp(1, max_h);
        (w, h)
    };

    if dst_w == snap.width && dst_h == snap.height {
        let mut rgba = bgra_to_rgba_bytes(&snap.bgra);
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        return Some((dst_w, dst_h, rgba));
    }

    let sw = snap.width as usize;
    let sh = snap.height as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let mut out = vec![0u8; dw * dh * 4];

    for dy in 0..dh {
        let sy0 = (dy * sh) / dh;
        let sy1 = (((dy + 1) * sh) / dh).max(sy0 + 1).min(sh);
        for dx in 0..dw {
            let sx0 = (dx * sw) / dw;
            let sx1 = (((dx + 1) * sw) / dw).max(sx0 + 1).min(sw);
            let mut r_sum = 0u64;
            let mut g_sum = 0u64;
            let mut b_sum = 0u64;
            let mut count = 0u64;
            for sy in sy0..sy1 {
                let row = sy * sw * 4;
                for sx in sx0..sx1 {
                    let idx = row + sx * 4;
                    b_sum += snap.bgra[idx] as u64;
                    g_sum += snap.bgra[idx + 1] as u64;
                    r_sum += snap.bgra[idx + 2] as u64;
                    count += 1;
                }
            }
            let half = count / 2;
            let dst_idx = (dy * dw + dx) * 4;
            out[dst_idx] = ((r_sum + half) / count) as u8;
            out[dst_idx + 1] = ((g_sum + half) / count) as u8;
            out[dst_idx + 2] = ((b_sum + half) / count) as u8;
            out[dst_idx + 3] = 255;
        }
    }

    Some((dst_w, dst_h, out))
}

/// One-shot capture helper for the Dock Window Fan: captures a visible non-minimized `hwnd` via
/// [`capture_window_bgra`] and immediately downscales it into an RGBA8 thumbnail `<= max_w x max_h`.
pub fn capture_window_rgba_thumbnail(
    hwnd: isize,
    max_w: u32,
    max_h: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    let snap = capture_window_bgra(hwnd)?;
    downscale_bgra_to_rgba_thumbnail(&snap, max_w, max_h)
}

fn read_extended_frame_rect(hwnd: HWND) -> Option<RECT> {
    let mut rc = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rc as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if ok {
        return Some(rc);
    }
    unsafe { GetWindowRect(hwnd, &mut rc) }.ok()?;
    Some(rc)
}

/// Computes `(crop_x, crop_y, vis_w, vis_h)` inside `PrintWindow`'s `GetWindowRect` surface
/// (`raw_rc`) corresponding to the visible `DWMWA_EXTENDED_FRAME_BOUNDS` rectangle (`vis_rc`),
/// stripping Windows 10/11's invisible resize borders (`~7 DIP` on left/right/bottom) so the
/// captured texture never shifts right by `+8..11px` or shows a left black border.
pub(crate) fn compute_print_window_crop(
    raw_rc: RECT,
    vis_rc: RECT,
) -> Option<(i32, i32, i32, i32)> {
    let raw_w = raw_rc.right - raw_rc.left;
    let raw_h = raw_rc.bottom - raw_rc.top;
    if raw_w <= 16 || raw_h <= 16 || raw_w > 8192 || raw_h > 8192 {
        return None;
    }
    let crop_x = (vis_rc.left - raw_rc.left).clamp(0, raw_w - 1);
    let crop_y = (vis_rc.top - raw_rc.top).clamp(0, raw_h - 1);
    let vis_w = (vis_rc.right - vis_rc.left).min(raw_w - crop_x);
    let vis_h = (vis_rc.bottom - vis_rc.top).min(raw_h - crop_y);
    if vis_w <= 16 || vis_h <= 16 {
        return None;
    }
    Some((crop_x, crop_y, vis_w, vis_h))
}

fn clamp_rect_to_virtual_screen(rc: RECT) -> Option<RECT> {
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if vw <= 0 || vh <= 0 {
        return Some(rc);
    }
    let clamped = RECT {
        left: rc.left.max(vx),
        top: rc.top.max(vy),
        right: rc.right.min(vx + vw),
        bottom: rc.bottom.min(vy + vh),
    };
    ((clamped.right - clamped.left) > 16 && (clamped.bottom - clamped.top) > 16).then_some(clamped)
}

/// Returns `true` when `hwnd` is the foreground window or the topmost visible external application
/// window covering its own center point, so screen-DC capture (`GetDC(None)`) faithfully sees its
/// live pixels instead of another overlapping app window.
fn is_window_visually_frontmost(hwnd: HWND, vis_rc: RECT) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg == hwnd {
        return true;
    }
    let self_pid = unsafe { GetCurrentProcessId() };
    let cx = (vis_rc.left + vis_rc.right) / 2;
    let cy = (vis_rc.top + vis_rc.bottom) / 2;
    let mut cur = unsafe { GetTopWindow(None) }.unwrap_or_default();
    while !cur.0.is_null() {
        if cur == hwnd {
            return true;
        }
        if unsafe { IsWindowVisible(cur) }.as_bool() && !unsafe { IsIconic(cur) }.as_bool() {
            let mut cloaked: u32 = 0;
            let is_cloaked = unsafe {
                DwmGetWindowAttribute(
                    cur,
                    DWMWA_CLOAKED,
                    (&mut cloaked as *mut u32).cast::<c_void>(),
                    size_of::<u32>() as u32,
                )
            }
            .is_ok()
                && cloaked != 0;
            if is_cloaked {
                cur = unsafe { GetWindow(cur, GW_HWNDNEXT) }.unwrap_or_default();
                continue;
            }
            let mut pid = 0u32;
            unsafe {
                let _ = GetWindowThreadProcessId(cur, Some(&mut pid));
            }
            let ex = unsafe { GetWindowLongPtrW(cur, GWL_EXSTYLE) } as u32;
            let is_overlay =
                pid == self_pid || (ex & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0;
            if !is_overlay {
                let mut rc = RECT::default();
                if unsafe { GetWindowRect(cur, &mut rc) }.is_ok()
                    && rc.right > rc.left
                    && rc.bottom > rc.top
                    && cx >= rc.left
                    && cx < rc.right
                    && cy >= rc.top
                    && cy < rc.bottom
                {
                    return false;
                }
            }
        }
        cur = unsafe { GetWindow(cur, GW_HWNDNEXT) }.unwrap_or_default();
    }
    false
}

/// Samples a `PrintWindow` BGRA buffer inside `(crop_x, crop_y, vis_w, vis_h)` and returns `true`
/// if more than 1% of pixels contain non-black RGB content (`R|G|B >= 16`). Rejects both untouched
/// zeroed buffers (UIPI-blocked elevated windows) and opaque-black DX12/GPUI `PrintWindow` frames.
fn print_window_buffer_has_visible_content(
    raw_slice: &[u8],
    raw_w: usize,
    crop_x: usize,
    crop_y: usize,
    vis_w: usize,
    vis_h: usize,
) -> bool {
    let step_x = (vis_w / 64).max(1);
    let step_y = (vis_h / 64).max(1);
    let mut lit = 0usize;
    let mut total = 0usize;
    let mut y = crop_y;
    let y_end = crop_y.saturating_add(vis_h);
    let x_end = crop_x.saturating_add(vis_w);
    while y < y_end {
        let row_off = y * raw_w * 4;
        let mut x = crop_x;
        while x < x_end {
            let idx = row_off + x * 4;
            if idx + 3 < raw_slice.len() {
                total += 1;
                if raw_slice[idx] >= 16 || raw_slice[idx + 1] >= 16 || raw_slice[idx + 2] >= 16 {
                    lit += 1;
                }
            }
            x += step_x;
        }
        y += step_y;
    }
    total > 0 && lit * 100 > total
}

/// Captures a rectangle (`vis_rc`) from `src_dc` via `BitBlt` (1:1) or `StretchBlt` (`HALFTONE`),
/// returning an opaque (`alpha = 255`) `dst_w x dst_h` BGRA pixel buffer.
fn capture_dc_rect_bgra(
    src_dc: HDC,
    vis_rc: RECT,
    dst_w: u32,
    dst_h: u32,
) -> Option<Vec<u8>> {
    let src_w = vis_rc.right - vis_rc.left;
    let src_h = vis_rc.bottom - vis_rc.top;
    if src_w <= 0 || src_h <= 0 || dst_w == 0 || dst_h == 0 {
        return None;
    }
    let dst_dc = OwnedCompatDc::create_compatible(Some(src_dc)).ok()?;
    let dst_bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: dst_w as i32,
            biHeight: -(dst_h as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut dst_bits = std::ptr::null_mut();
    let dst_bmp_raw = unsafe {
        CreateDIBSection(
            Some(src_dc),
            &dst_bmi,
            DIB_RGB_COLORS,
            &mut dst_bits,
            None,
            0,
        )
    }
    .ok()?;
    let dst_bmp = OwnedHBitmap(dst_bmp_raw);
    if dst_bits.is_null() {
        return None;
    }
    let _dst_sel = SelectedGdiObject::select(&dst_dc, HGDIOBJ(dst_bmp.0.0));
    let out = unsafe {
        let ok = if dst_w as i32 == src_w && dst_h as i32 == src_h {
            BitBlt(
                dst_dc.0,
                0,
                0,
                dst_w as i32,
                dst_h as i32,
                Some(src_dc),
                vis_rc.left,
                vis_rc.top,
                SRCCOPY,
            )
            .is_ok()
        } else {
            let _ = SetStretchBltMode(dst_dc.0, HALFTONE);
            let _ = SetBrushOrgEx(dst_dc.0, 0, 0, None);
            StretchBlt(
                dst_dc.0,
                0,
                0,
                dst_w as i32,
                dst_h as i32,
                Some(src_dc),
                vis_rc.left,
                vis_rc.top,
                src_w,
                src_h,
                SRCCOPY,
            )
            .as_bool()
        };
        let _ = GdiFlush();
        let byte_len = (dst_w as usize) * (dst_h as usize) * 4;
        let mut pixels = if ok {
            std::slice::from_raw_parts(dst_bits as *const u8, byte_len).to_vec()
        } else {
            Vec::new()
        };
        if pixels.is_empty() {
            return None;
        }
        for px in pixels.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        pixels
    };
    Some(out)
}

/// Captures a live screen rectangle (`vis_rc`) directly from the DWM-composited desktop screen DC
/// (`GetDC(None)` -> `BitBlt`/`StretchBlt` with `HALFTONE`), providing full-resolution Genie
/// snapshots for GPUI / DX12 DirectComposition and elevated High-IL windows where `PrintWindow`
/// fails or returns black.
fn capture_screen_rect_bgra(
    screen_dc: &OwnedScreenDc,
    vis_rc: RECT,
    dst_w: u32,
    dst_h: u32,
) -> Option<Vec<u8>> {
    capture_dc_rect_bgra(screen_dc.0, vis_rc, dst_w, dst_h)
}

/// Captures `hwnd` into a `BGRA` snapshot (clamped to `1280px` wide) using `PrintWindow(PW_RENDERFULLCONTENT)`,
/// cropping away Windows 11's invisible DWM resize borders so Genie aligns to `0.0px` with the real window.
/// When `PrintWindow` fails or returns an all-black frame (e.g. elevated UIPI apps such as
/// `argus-admin.exe` or DX12/GPUI DirectComposition windows) and `hwnd` is frontmost/unoccluded,
/// transparently falls back to live DWM desktop screen-DC capture (`GetDC(None)`).
pub fn capture_window_bgra(hwnd_raw: isize) -> Option<WindowBgraSnapshot> {
    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
        || !unsafe { IsWindowVisible(hwnd) }.as_bool()
        || unsafe { IsIconic(hwnd) }.as_bool()
    {
        return None;
    }

    let mut raw_rc = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut raw_rc) }.ok()?;
    let mut vis_rc = read_extended_frame_rect(hwnd)?;
    let is_maximized = unsafe { IsZoomed(hwnd) }.as_bool();
    if is_maximized {
        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            vis_rc.left = vis_rc.left.max(mi.rcMonitor.left);
            vis_rc.top = vis_rc.top.max(mi.rcMonitor.top);
            vis_rc.right = vis_rc.right.min(mi.rcMonitor.right);
            vis_rc.bottom = vis_rc.bottom.min(mi.rcMonitor.bottom);
        }
    }
    vis_rc = clamp_rect_to_virtual_screen(vis_rc)?;

    let (crop_x, crop_y, full_w, full_h) = compute_print_window_crop(raw_rc, vis_rc)?;
    let raw_w = (raw_rc.right - raw_rc.left) as u32;
    let raw_h = (raw_rc.bottom - raw_rc.top) as u32;

    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }

    let vis_w_u32 = full_w as u32;
    let vis_h_u32 = full_h as u32;
    let dst_w = vis_w_u32.min(MAX_SNAP_WIDTH_PX);
    let dst_h =
        ((f64::from(vis_h_u32) * f64::from(dst_w) / f64::from(vis_w_u32)).round() as u32).max(1);

    let screen_dc = OwnedScreenDc::acquire().ok()?;
    let print_bgra: Option<Vec<u8>> = (|| {
        let src_dc = OwnedCompatDc::create_compatible(Some(screen_dc.0)).ok()?;
        let src_bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: raw_w as i32,
                biHeight: -(raw_h as i32),
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut src_bits = std::ptr::null_mut();
        let src_bmp_raw = unsafe {
            CreateDIBSection(
                Some(screen_dc.0),
                &src_bmi,
                DIB_RGB_COLORS,
                &mut src_bits,
                None,
                0,
            )
        }
        .ok()?;
        let src_bmp = OwnedHBitmap(src_bmp_raw);
        if src_bits.is_null() {
            return None;
        }

        let _src_sel = SelectedGdiObject::select(&src_dc, HGDIOBJ(src_bmp.0.0));
        unsafe {
            let printed = PrintWindow(hwnd, src_dc.0, PRINT_WINDOW_FLAGS(2)).as_bool();
            let _ = GdiFlush();

            if !printed {
                return None;
            }

            let raw_byte_len = (raw_w as usize) * (raw_h as usize) * 4;
            let raw_slice = std::slice::from_raw_parts(src_bits as *const u8, raw_byte_len);
            if !print_window_buffer_has_visible_content(
                raw_slice,
                raw_w as usize,
                crop_x as usize,
                crop_y as usize,
                vis_w_u32 as usize,
                vis_h_u32 as usize,
            ) {
                return None;
            }

            if crop_x == 0 && crop_y == 0 && dst_w == raw_w && dst_h == raw_h {
                let mut out = raw_slice.to_vec();
                for px in out.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
                Some(out)
            } else {
                let dst_dc = OwnedCompatDc::create_compatible(Some(screen_dc.0)).ok()?;
                let dst_bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: dst_w as i32,
                        biHeight: -(dst_h as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut dst_bits = std::ptr::null_mut();
                let dst_bmp_raw = CreateDIBSection(
                    Some(screen_dc.0),
                    &dst_bmi,
                    DIB_RGB_COLORS,
                    &mut dst_bits,
                    None,
                    0,
                )
                .ok()?;
                let dst_bmp = OwnedHBitmap(dst_bmp_raw);
                if dst_bits.is_null() {
                    return None;
                }
                let _dst_sel = SelectedGdiObject::select(&dst_dc, HGDIOBJ(dst_bmp.0.0));
                if dst_w == vis_w_u32 && dst_h == vis_h_u32 {
                    let _ = BitBlt(
                        dst_dc.0,
                        0,
                        0,
                        dst_w as i32,
                        dst_h as i32,
                        Some(src_dc.0),
                        crop_x,
                        crop_y,
                        SRCCOPY,
                    );
                } else {
                    let _ = SetStretchBltMode(dst_dc.0, HALFTONE);
                    let _ = SetBrushOrgEx(dst_dc.0, 0, 0, None);
                    let _ = StretchBlt(
                        dst_dc.0,
                        0,
                        0,
                        dst_w as i32,
                        dst_h as i32,
                        Some(src_dc.0),
                        crop_x,
                        crop_y,
                        full_w,
                        full_h,
                        SRCCOPY,
                    );
                }
                let _ = GdiFlush();
                let byte_len = (dst_w as usize) * (dst_h as usize) * 4;
                let mut out = std::slice::from_raw_parts(dst_bits as *const u8, byte_len).to_vec();
                for px in out.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
                Some(out)
            }
        }
    })();

    let bgra = match print_bgra {
        Some(buf) => buf,
        None if is_window_visually_frontmost(hwnd, vis_rc) => {
            capture_screen_rect_bgra(&screen_dc, vis_rc, dst_w, dst_h)?
        }
        None => return None,
    };

    let now_seq = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(1);

    Some(WindowBgraSnapshot {
        bgra,
        width: dst_w,
        height: dst_h,
        x_px: vis_rc.left,
        y_px: vis_rc.top,
        w_px: full_w,
        h_px: full_h,
        pid,
        is_maximized,
        seq: now_seq,
    })
}

/// Bounded LRU snapshot cache with optional WIC PNG disk persistence for minimized windows.
pub struct GenieSnapshotCache {
    entries: HashMap<isize, WindowBgraSnapshot>,
    max_entries: usize,
    max_bytes: usize,
    cache_dir: Option<PathBuf>,
    next_seq: u64,
}

impl Default for GenieSnapshotCache {
    fn default() -> Self {
        let mut cache = Self::new(
            DEFAULT_CACHE_MAX_ENTRIES,
            DEFAULT_CACHE_MAX_BYTES,
            default_genie_cache_dir(),
        );
        let _ = cache.prune_dead_windows();
        cache
    }
}

/// Returns `true` when `hwnd` is a non-null, currently valid Win32 `HWND` (`IsWindow`).
#[inline]
pub fn is_live_window(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut c_void))) }.as_bool()
}

fn is_live_window_matching_pid(hwnd: isize, expected_pid: u32) -> bool {
    if !is_live_window(hwnd) {
        return false;
    }
    if expected_pid == 0 {
        return true;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid));
    }
    pid == expected_pid
}

/// Returns `true` when `hwnd` currently belongs to a live OS window owned by a different PID than
/// `expected_pid` (meaning Windows recycled `hwnd` to another process after snapshot capture).
fn is_pid_mismatched_on_live_window(hwnd: isize, expected_pid: u32) -> bool {
    if expected_pid == 0 || !is_live_window(hwnd) {
        return false;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid));
    }
    pid != 0 && pid != expected_pid
}

fn default_genie_cache_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|base| base.join("rune-mac-shell").join("genie_cache"))
}

impl GenieSnapshotCache {
    /// Creates a cache bounded by `max_entries` and `max_bytes`, optionally spilling to `cache_dir`.
    pub fn new(max_entries: usize, max_bytes: usize, cache_dir: Option<PathBuf>) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1024),
            cache_dir,
            next_seq: 1,
        }
    }

    /// Stores an in-memory pre-captured snapshot for an open external window WITHOUT flushing PNG
    /// bytes to disk until/unless the window actually minimizes via [`Self::promote_to_minimized`].
    pub fn insert_pre_capture(&mut self, hwnd: isize, mut snapshot: WindowBgraSnapshot) {
        snapshot.seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.entries.insert(hwnd, snapshot);
        self.evict_if_needed();
    }

    /// Inserts `snapshot` for `hwnd`, enforces LRU/byte limits, and optionally writes WIC PNG to disk.
    pub fn insert(&mut self, hwnd: isize, mut snapshot: WindowBgraSnapshot) {
        snapshot.seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.persist_to_disk(hwnd, &snapshot);
        self.entries.insert(hwnd, snapshot);
        self.evict_if_needed();
    }

    /// Promotes an existing RAM pre-capture for `hwnd` to minimized storage (persisting WIC PNG).
    pub fn promote_to_minimized(&mut self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        let mut existing = self.entries.get_key_value(&hwnd)?.1.clone();
        if is_pid_mismatched_on_live_window(hwnd, existing.pid) {
            self.remove(hwnd);
            return None;
        }
        existing.seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.persist_to_disk(hwnd, &existing);
        self.entries.insert(hwnd, existing.clone());
        Some(existing)
    }

    /// Read-only in-memory snapshot peek (zero disk I/O, no LRU mutation) validating PID match.
    pub fn peek_ram(&self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        let (_, existing) = self.entries.get_key_value(&hwnd)?;
        if is_pid_mismatched_on_live_window(hwnd, existing.pid) {
            return None;
        }
        Some(existing.clone())
    }

    /// Read-only preview lookup (RAM first, then WIC PNG disk fallback) without mutating LRU state,
    /// intended for Window Fan background thumbnail workers showing minimized window previews.
    pub fn load_preview(&self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        if let Some(ram) = self.peek_ram(hwnd) {
            return Some(ram);
        }
        if self.entries.contains_key(&hwnd) {
            return None;
        }
        self.load_from_disk(hwnd)
    }

    /// Retrieves a cached snapshot from RAM first, falling back to the WIC PNG disk cache if present.
    pub fn lookup(&mut self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        if let Some((_, existing)) = self.entries.get_key_value(&hwnd)
            && !is_pid_mismatched_on_live_window(hwnd, existing.pid)
        {
            return Some(existing.clone());
        }
        if self.entries.contains_key(&hwnd) {
            self.remove(hwnd);
            return None;
        }
        let loaded = self.load_from_disk(hwnd)?;
        self.entries.insert(hwnd, loaded.clone());
        self.evict_if_needed();
        Some(loaded)
    }

    /// Removes any in-memory or disk-cached snapshot for `hwnd`.
    pub fn remove(&mut self, hwnd: isize) {
        self.entries.remove(&hwnd);
        if let Some(ref dir) = self.cache_dir {
            Self::remove_disk_files_for_hwnd(dir, hwnd);
        }
    }

    /// Prunes closed `!IsWindow` HWNDs (and PID-reused HWNDs) from in-memory RAM cache ONLY
    /// without touching the filesystem (zero `read_dir` I/O when no minimized disk cache exists).
    pub fn prune_dead_ram_only(&mut self) -> usize {
        let dead_ram: Vec<isize> = self
            .entries
            .iter()
            .filter(|(hwnd, snap)| !is_live_window_matching_pid(**hwnd, snap.pid))
            .map(|(&hwnd, _)| hwnd)
            .collect();
        let removed = dead_ram.len();
        for hwnd in dead_ram {
            self.entries.remove(&hwnd);
        }
        removed
    }

    /// Prunes closed `!IsWindow` HWNDs (and PID-reused HWNDs) from both RAM and the WIC PNG disk
    /// cache directory, and caps total on-disk PNG count to [`MAX_DISK_CACHE_FILES`].
    pub fn prune_dead_windows(&mut self) -> usize {
        let mut removed = self.prune_dead_ram_only();
        let Some(ref dir) = self.cache_dir else {
            return removed;
        };
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            return removed;
        };
        let mut live_files: Vec<(PathBuf, SystemTime)> = Vec::new();
        for item in read_dir.flatten() {
            let path = item.path();
            let name = item.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".png") {
                continue;
            }
            let stem = name.trim_end_matches(".png");
            let parts: Vec<&str> = stem.split('_').collect();
            let keep = if parts.len() == 6
                && let (Ok(hwnd), Ok(pid)) = (parts[0].parse::<isize>(), parts[1].parse::<u32>())
            {
                is_live_window_matching_pid(hwnd, pid)
            } else {
                false
            };
            if !keep {
                if std::fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            } else {
                let mtime = item
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(UNIX_EPOCH);
                live_files.push((path, mtime));
            }
        }
        if live_files.len() > MAX_DISK_CACHE_FILES {
            live_files.sort_by_key(|(_, mtime)| *mtime);
            let excess = live_files.len() - MAX_DISK_CACHE_FILES;
            for (path, _) in live_files.into_iter().take(excess) {
                if std::fs::remove_file(path).is_ok() {
                    removed += 1;
                }
            }
        }
        removed
    }

    fn remove_disk_files_for_hwnd(dir: &Path, hwnd: isize) {
        if let Ok(read_dir) = std::fs::read_dir(dir) {
            let prefix = format!("{hwnd}_");
            for item in read_dir.flatten() {
                let name = item.file_name().to_string_lossy().into_owned();
                if name.starts_with(&prefix) && name.ends_with(".png") {
                    let _ = std::fs::remove_file(item.path());
                }
            }
        }
    }

    /// Returns total in-memory BGRA bytes across currently cached snapshots.
    pub fn total_bytes(&self) -> usize {
        self.entries.values().map(|s| s.bgra.len()).sum()
    }

    /// Returns number of currently held in-memory snapshots.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true if no snapshots are held in memory.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn evict_if_needed(&mut self) {
        while self.entries.len() > self.max_entries || (self.entries.len() > 1 && self.total_bytes() > self.max_bytes) {
            let oldest_key = self
                .entries
                .iter()
                .min_by_key(|(_, snap)| snap.seq)
                .map(|(&k, _)| k);
            let Some(victim) = oldest_key else {
                break;
            };
            self.entries.remove(&victim);
        }
    }

    fn persist_to_disk(&self, hwnd: isize, snap: &WindowBgraSnapshot) {
        let Some(ref dir) = self.cache_dir else {
            return;
        };
        if snap.width == 0 || snap.height == 0 {
            return;
        }
        let rgba = bgra_to_rgba_bytes(&snap.bgra);
        let Ok(png_bytes) = encode_rgba_png_wic(snap.width, snap.height, &rgba) else {
            return;
        };
        let _ = std::fs::create_dir_all(dir);
        Self::remove_disk_files_for_hwnd(dir, hwnd);
        let path = Self::disk_path(dir, hwnd, snap);
        let _ = std::fs::write(path, png_bytes);
    }

    fn load_from_disk(&self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        let dir = self.cache_dir.as_ref()?;
        let entries = std::fs::read_dir(dir).ok()?;
        let prefix = format!("{hwnd}_");
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(&prefix) || !name.ends_with(".png") {
                continue;
            }
            let stem = name.trim_end_matches(".png");
            let parts: Vec<&str> = stem.split('_').collect();
            if parts.len() != 6 {
                continue;
            }
            let (Ok(pid), Ok(x_px), Ok(y_px), Ok(w_px), Ok(h_px)) = (
                parts[1].parse::<u32>(),
                parts[2].parse::<i32>(),
                parts[3].parse::<i32>(),
                parts[4].parse::<i32>(),
                parts[5].parse::<i32>(),
            ) else {
                continue;
            };
            if w_px <= 0 || h_px <= 0 {
                continue;
            }
            if is_pid_mismatched_on_live_window(hwnd, pid) {
                let _ = std::fs::remove_file(entry.path());
                continue;
            }
            let _com = crate::ComGuard::init_mta();
            let Ok(bytes) = std::fs::read(entry.path()) else {
                continue;
            };
            let Ok(decoded) = decode_png_bytes_wic(&bytes) else {
                continue;
            };
            let bgra = rgba_to_bgra_opaque(&decoded.pixels);
            return Some(WindowBgraSnapshot {
                bgra,
                width: decoded.width,
                height: decoded.height,
                x_px,
                y_px,
                w_px,
                h_px,
                pid,
                is_maximized: false,
                seq: 0,
            });
        }
        None
    }

    fn disk_path(dir: &Path, hwnd: isize, snap: &WindowBgraSnapshot) -> PathBuf {
        dir.join(format!(
            "{hwnd}_{}_{}_{}_{}_{}.png",
            snap.pid, snap.x_px, snap.y_px, snap.w_px, snap.h_px
        ))
    }
}

/// Queries the restored screen-pixel bounds `(x_px, y_px, w_px, h_px, was_maximized)` for
/// a minimized/hidden window using `GetWindowPlacement` (`rcNormalPosition` + `WPF_RESTORETOMAXIMIZED`).
pub fn query_window_restore_rect(hwnd_raw: isize) -> Option<(i32, i32, i32, i32, bool)> {
    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return None;
    }
    let mut wp = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut wp) }.ok()?;
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return None;
    }
    let work = mi.rcWork;
    let was_maximized = (wp.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0;
    if was_maximized {
        let w = (work.right - work.left).max(120);
        let h = (work.bottom - work.top).max(90);
        return Some((work.left, work.top, w, h, true));
    }
    let r = wp.rcNormalPosition;
    let w = (r.right - r.left).max(120);
    let h = (r.bottom - r.top).max(90);
    let mon_w = (mi.rcMonitor.right - mi.rcMonitor.left).max(320);
    let mon_h = (mi.rcMonitor.bottom - mi.rcMonitor.top).max(240);
    let ox = work.left - mi.rcMonitor.left;
    let oy = work.top - mi.rcMonitor.top;
    let x = (r.left + ox).clamp(work.left, (work.right - 120).max(work.left));
    let y = (r.top + oy).clamp(work.top, (work.bottom - 90).max(work.top));
    Some((x, y, w.min(mon_w), h.min(mon_h), false))
}

/// Trigger payload fired when an external window starts minimizing via `HTMINBUTTON` or
/// `EVENT_SYSTEM_MINIMIZESTART`.
#[derive(Debug, Clone)]
pub struct GenieMinimizeTrigger {
    pub hwnd: isize,
    pub snapshot: Option<WindowBgraSnapshot>,
}

unsafe extern "system" fn genie_mouse_ll_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let msg = wparam.0 as u32;
        if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP {
            let ms = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
            let ev = if msg == WM_LBUTTONDOWN {
                HookMouseEvent::Down(ms.pt.x, ms.pt.y)
            } else {
                HookMouseEvent::Up(ms.pt.x, ms.pt.y)
            };
            if let Ok(guard) = hook_tx_slot().try_lock()
                && let Some((tx, animations_disabled)) = guard.as_ref()
                && !animations_disabled.load(Ordering::Acquire)
            {
                let _ = tx.try_send(ev);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn genie_minimize_winevent_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.is_invalid() {
        return;
    }
    if event != EVENT_SYSTEM_MINIMIZESTART {
        return;
    }
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 || pid == crate::window_tracker::current_process_id_cached() {
        return;
    }
    if unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
        return;
    }
    if let Ok(guard) = hook_tx_slot().try_lock()
        && let Some((tx, animations_disabled)) = guard.as_ref()
        && !animations_disabled.load(Ordering::Acquire)
    {
        let _ = tx.try_send(HookMouseEvent::WinEventMinimizeStart(hwnd.0 as isize));
    }
}

fn query_nchittest_at(hwnd: HWND, x: i32, y: i32) -> Option<isize> {
    let packed_lparam = (((y as i16 as u16 as u32) << 16) | (x as i16 as u16 as u32)) as isize;
    let mut hit_res: usize = 0;
    let res = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NCHITTEST,
            WPARAM(0),
            LPARAM(packed_lparam),
            SMTO_ABORTIFHUNG,
            NCHITTEST_TIMEOUT_MS,
            Some(&mut hit_res),
        )
    };
    if res.0 != 0 {
        Some(hit_res as isize)
    } else {
        None
    }
}

fn root_window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        utf16_slice_to_string(&buf[..len as usize])
    }
}

fn is_eligible_root_window(root: HWND, self_pid: u32) -> bool {
    if root.0.is_null() || !unsafe { IsWindow(Some(root)) }.as_bool() {
        return false;
    }
    if find_desktop_listview_hwnd() == Some(root.0 as isize)
        || find_explorer_primary_tray_hwnd() == Some(root)
    {
        return false;
    }
    let class = root_window_class_name(root);
    if is_shell_desktop_or_taskbar_class(&class) {
        return false;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(root, Some(&mut pid));
    }
    pid != 0 && pid != self_pid
}

fn is_eligible_min_button_target(x: i32, y: i32, self_pid: u32) -> Option<HWND> {
    let hit_hwnd = unsafe { WindowFromPoint(POINT { x, y }) };
    if hit_hwnd.0.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(hit_hwnd, GA_ROOT) };
    if !is_eligible_root_window(root, self_pid) {
        return None;
    }
    if query_nchittest_at(root, x, y) == Some(HTMINBUTTON as isize) {
        Some(root)
    } else {
        None
    }
}

/// Internal Win32 hook operations abstraction so [`GenieHookWorkerCore`] can be unit-tested
/// deterministically (verifying 0 captures / 0 `WM_NCHITTEST` / 0 triggers when animations are disabled).
trait GenieHookWorkerOps {
    fn hit_test_min_button_root(&mut self, x: i32, y: i32) -> Option<isize>;
    fn capture_bgra(&mut self, hwnd: isize) -> Option<WindowBgraSnapshot>;
    fn is_min_button_or_iconic(&mut self, hwnd: isize, x: i32, y: i32) -> bool;
    fn is_eligible_root(&mut self, hwnd: isize) -> bool;
}

struct Win32GenieHookWorkerOps {
    self_pid: u32,
}

impl GenieHookWorkerOps for Win32GenieHookWorkerOps {
    fn hit_test_min_button_root(&mut self, x: i32, y: i32) -> Option<isize> {
        is_eligible_min_button_target(x, y, self.self_pid).map(|h| h.0 as isize)
    }

    fn capture_bgra(&mut self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        capture_window_bgra(hwnd)
    }

    fn is_min_button_or_iconic(&mut self, hwnd: isize, x: i32, y: i32) -> bool {
        let root = HWND(hwnd as *mut c_void);
        let still_min_btn = query_nchittest_at(root, x, y) == Some(HTMINBUTTON as isize);
        let already_iconic = unsafe { IsIconic(root) }.as_bool();
        still_min_btn || already_iconic
    }

    fn is_eligible_root(&mut self, hwnd: isize) -> bool {
        is_eligible_root_window(HWND(hwnd as *mut c_void), self.self_pid)
    }
}

struct GenieHookWorkerCore {
    animations_disabled: Arc<AtomicBool>,
    armed: Option<(isize, i32, i32, WindowBgraSnapshot)>,
    recent_triggered: HashMap<isize, Instant>,
}

impl GenieHookWorkerCore {
    fn new(animations_disabled: Arc<AtomicBool>) -> Self {
        Self {
            animations_disabled,
            armed: None,
            recent_triggered: HashMap::new(),
        }
    }

    /// Processes one queued hook event. Returns `false` on [`HookMouseEvent::Shutdown`].
    ///
    /// **Zero-capture bypass invariant:** When `animations_disabled` is `true`, strictly skips
    /// `WindowFromPoint` / `WM_NCHITTEST` / `PrintWindow(PW_RENDERFULLCONTENT)` / `BitBlt`
    /// captures and Genie minimize callback invocations, clearing any in-flight `armed` state.
    fn handle_event<O, F>(&mut self, ev: HookMouseEvent, now: Instant, ops: &mut O, on_minimize: &F) -> bool
    where
        O: GenieHookWorkerOps,
        F: Fn(GenieMinimizeTrigger),
    {
        if matches!(ev, HookMouseEvent::Shutdown) {
            self.armed = None;
            return false;
        }
        if self.animations_disabled.load(Ordering::Acquire) {
            self.armed = None;
            return true;
        }

        self.recent_triggered
            .retain(|_, ts| now.saturating_duration_since(*ts) < Duration::from_secs(1));

        match ev {
            HookMouseEvent::Down(x, y) => {
                self.armed = ops
                    .hit_test_min_button_root(x, y)
                    .and_then(|hwnd_raw| ops.capture_bgra(hwnd_raw).map(|s| (hwnd_raw, x, y, s)));
            }
            HookMouseEvent::Up(x, y) => {
                if let Some((hwnd_raw, dx, dy, snap)) = self.armed.take() {
                    let near = (x - dx).abs() <= 20 && (y - dy).abs() <= 20;
                    if near && ops.is_min_button_or_iconic(hwnd_raw, x, y) {
                        self.recent_triggered.insert(hwnd_raw, now);
                        on_minimize(GenieMinimizeTrigger {
                            hwnd: hwnd_raw,
                            snapshot: Some(snap),
                        });
                    }
                }
            }
            HookMouseEvent::WinEventMinimizeStart(hwnd_raw) => {
                let deduped = self
                    .recent_triggered
                    .get_key_value(&hwnd_raw)
                    .is_some_and(|(_, ts)| {
                        now.saturating_duration_since(*ts) < Duration::from_millis(500)
                    });
                if deduped || !ops.is_eligible_root(hwnd_raw) {
                    return true;
                }
                self.recent_triggered.insert(hwnd_raw, now);
                on_minimize(GenieMinimizeTrigger {
                    hwnd: hwnd_raw,
                    snapshot: None,
                });
            }
            HookMouseEvent::Shutdown => return false,
        }
        true
    }
}

/// Dedicated `WH_MOUSE_LL` + `EVENT_SYSTEM_MINIMIZESTART` detector capturing both classic
/// `HTMINBUTTON` titlebars and modern custom-chrome apps (Chrome/Edge/VSCode/Electron/Win+Down).
///
/// Supports live runtime animation-disable synchronization via [`Self::start_with_disabled_flag`]
/// or [`Self::set_animations_disabled`]: when disabled, 100% bypasses `PrintWindow`/`BitBlt`
/// captures, `WM_NCHITTEST`, and Genie overlay triggers without restarting the hook thread.
pub struct GenieMinimizeHook {
    pump_tid: Arc<AtomicU32>,
    animations_disabled: Arc<AtomicBool>,
    worker_tx: SyncSender<HookMouseEvent>,
    pump_thread: Option<JoinHandle<()>>,
    worker_thread: Option<JoinHandle<()>>,
}

static ACTIVE_HOOK_INSTANCES: AtomicUsize = AtomicUsize::new(0);

impl GenieMinimizeHook {
    /// Starts the non-blocking mouse + WinEvent minimize pump and detector worker with animations
    /// initially enabled (`animations_disabled == false`).
    pub fn start<F>(on_minimize: F) -> Result<Self>
    where
        F: Fn(GenieMinimizeTrigger) + Send + Sync + 'static,
    {
        Self::start_with_disabled_flag(Arc::new(AtomicBool::new(false)), on_minimize)
    }

    /// Starts the non-blocking mouse + WinEvent minimize pump and detector worker wired to a
    /// live-synchronized `animations_disabled` flag (`true` => 100% bypass of `PrintWindow`,
    /// `BitBlt`, `WM_NCHITTEST`, and `on_minimize`).
    pub fn start_with_disabled_flag<F>(
        animations_disabled: Arc<AtomicBool>,
        on_minimize: F,
    ) -> Result<Self>
    where
        F: Fn(GenieMinimizeTrigger) + Send + Sync + 'static,
    {
        let (tx, rx) = mpsc::sync_channel::<HookMouseEvent>(64);
        {
            let mut slot = hook_tx_slot().lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some((tx.clone(), Arc::clone(&animations_disabled)));
        }
        ACTIVE_HOOK_INSTANCES.fetch_add(1, Ordering::AcqRel);

        let self_pid = unsafe { GetCurrentProcessId() };
        let worker_disabled = Arc::clone(&animations_disabled);
        let worker_thread = std::thread::Builder::new()
            .name("rune-genie-hook-worker".into())
            .spawn(move || {
                let mut core = GenieHookWorkerCore::new(worker_disabled);
                let mut ops = Win32GenieHookWorkerOps { self_pid };
                for ev in rx {
                    if !core.handle_event(ev, Instant::now(), &mut ops, &on_minimize) {
                        break;
                    }
                }
            })
            .map_err(|e| ShellWin32Error::InvalidState(format!("spawn genie worker: {e}")))?;

        let pump_tid = Arc::new(AtomicU32::new(0));
        let pump_tid_clone = Arc::clone(&pump_tid);
        let pump_thread = std::thread::Builder::new()
            .name("rune-genie-mouse-ll".into())
            .spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                pump_tid_clone.store(tid, Ordering::Release);
                let hmod = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
                let hook: windows::core::Result<HHOOK> = unsafe {
                    SetWindowsHookExW(
                        WH_MOUSE_LL,
                        Some(genie_mouse_ll_proc),
                        Some(HINSTANCE(hmod.0)),
                        0,
                    )
                };
                let win_hook = unsafe {
                    SetWinEventHook(
                        EVENT_SYSTEM_MINIMIZESTART,
                        EVENT_SYSTEM_MINIMIZESTART,
                        None,
                        Some(genie_minimize_winevent_proc),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    )
                };
                let mut msg = MSG::default();
                while unsafe { GetMessageW(&mut msg, Some(HWND::default()), 0, 0) }.as_bool() {
                    unsafe {
                        let _ = DispatchMessageW(&msg);
                    }
                }
                if !win_hook.is_invalid() {
                    unsafe {
                        let _ = UnhookWinEvent(win_hook);
                    }
                }
                if let Ok(h) = hook {
                    unsafe {
                        let _ = UnhookWindowsHookEx(h);
                    }
                }
            })
            .map_err(|e| ShellWin32Error::InvalidState(format!("spawn genie mouse hook: {e}")))?;

        Ok(Self {
            pump_tid,
            animations_disabled,
            worker_tx: tx,
            pump_thread: Some(pump_thread),
            worker_thread: Some(worker_thread),
        })
    }

    /// Updates the live runtime bypass flag (`true` => immediately skip all captures & triggers).
    #[inline]
    pub fn set_animations_disabled(&self, disabled: bool) {
        self.animations_disabled.store(disabled, Ordering::Release);
    }

    /// Returns the current runtime bypass flag value.
    #[inline]
    pub fn is_animations_disabled(&self) -> bool {
        self.animations_disabled.load(Ordering::Acquire)
    }

    /// Clones the shared `Arc<AtomicBool>` bypass flag so external listeners (e.g. `WM_SETTINGCHANGE`)
    /// can synchronize animation-disabled state lock-free.
    #[inline]
    pub fn animations_disabled_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.animations_disabled)
    }
}

impl Drop for GenieMinimizeHook {
    fn drop(&mut self) {
        if ACTIVE_HOOK_INSTANCES.fetch_sub(1, Ordering::AcqRel) <= 1
            && let Ok(mut slot) = hook_tx_slot().try_lock()
        {
            *slot = None;
        }
        let _ = self.worker_tx.try_send(HookMouseEvent::Shutdown);
        let tid = self.pump_tid.swap(0, Ordering::AcqRel);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(h) = self.pump_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.worker_thread.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_cache_enforces_lru_and_wic_disk_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "rune_genie_cache_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let mut cache = GenieSnapshotCache::new(2, 1024, Some(dir.clone()));
        let mk_snap = |b: u8| WindowBgraSnapshot {
            bgra: [b, 128, 200, 255].repeat(16),
            width: 4,
            height: 4,
            x_px: 100,
            y_px: 120,
            w_px: 800,
            h_px: 600,
            pid: 4242,
            is_maximized: false,
            seq: 0,
        };

        // Pre-capture stays in RAM without flushing PNG until promoted.
        cache.insert_pre_capture(202, mk_snap(55));
        assert!(cache.promote_to_minimized(202).is_some());
        cache.remove(202);

        cache.insert(101, mk_snap(10));
        cache.insert(102, mk_snap(20));
        cache.insert(103, mk_snap(30));

        // In-memory LRU cap = 2 keeps newest two in RAM while older entry spills cleanly to WIC PNG disk.
        assert_eq!(cache.len(), 2);
        assert!(cache.lookup(103).is_some());
        let reloaded = cache.lookup(101).expect("disk WIC fallback reloads evicted hwnd");
        assert_eq!(reloaded.width, 4);
        assert_eq!(reloaded.height, 4);
        assert_eq!(reloaded.bgra[3], 255);
        assert_eq!(reloaded.bgra[0], 10);

        assert_eq!(query_window_restore_rect(0), None);

        cache.remove(101);
        cache.remove(102);
        cache.remove(103);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bgra_rgba_conversions_preserve_channels_and_set_opaque_alpha() {
        let bgra = [10u8, 20, 30, 0, 5, 6, 7, 128];
        let rgba = bgra_to_rgba_bytes(&bgra);
        assert_eq!(rgba, [30u8, 20, 10, 0, 7, 6, 5, 128]);
        let back = rgba_to_bgra_opaque(&rgba);
        assert_eq!(back, [10u8, 20, 30, 255, 5, 6, 7, 255]);
    }

    #[test]
    fn print_window_crop_strips_dwm_invisible_frame_borders() {
        let raw = RECT {
            left: 535,
            top: 140,
            right: 1757,
            bottom: 951,
        };
        let vis = RECT {
            left: 546,
            top: 140,
            right: 1746,
            bottom: 940,
        };
        let (cx, cy, vw, vh) = compute_print_window_crop(raw, vis).expect("valid crop");
        assert_eq!((cx, cy), (11, 0));
        assert_eq!((vw, vh), (1200, 800));
    }

    #[test]
    fn downscale_bgra_to_rgba_thumbnail_preserves_aspect_swizzles_and_reads_cache_preview() {
        // 1920x1080 wide snapshot -> fits <= 220x140 at 220x124 with BGRA(40, 120, 200) -> RGBA(200, 120, 40, 255).
        let wide_snap = WindowBgraSnapshot {
            bgra: [40u8, 120, 200, 0].repeat(1920 * 1080),
            width: 1920,
            height: 1080,
            x_px: 0,
            y_px: 0,
            w_px: 1920,
            h_px: 1080,
            pid: 0,
            is_maximized: false,
            seq: 1,
        };
        let (tw, th, rgba) =
            downscale_bgra_to_rgba_thumbnail(&wide_snap, 220, 140).expect("wide thumbnail");
        assert_eq!((tw, th), (220, 124));
        assert_eq!(rgba.len(), (tw * th * 4) as usize);
        assert_eq!(&rgba[0..4], &[200, 120, 40, 255]);

        // Tall 600x1200 snapshot -> fits <= 220x140 at 70x140.
        let tall_snap = WindowBgraSnapshot {
            bgra: [10u8, 20, 30, 255].repeat(600 * 1200),
            width: 600,
            height: 1200,
            x_px: 0,
            y_px: 0,
            w_px: 600,
            h_px: 1200,
            pid: 0,
            is_maximized: false,
            seq: 2,
        };
        let (tw2, th2, _) =
            downscale_bgra_to_rgba_thumbnail(&tall_snap, 220, 140).expect("tall thumbnail");
        assert_eq!((tw2, th2), (70, 140));

        // Small 100x80 snapshot -> kept at exact 100x80 without upscaling, and read-only `load_preview` works.
        let small_snap = WindowBgraSnapshot {
            bgra: [15u8, 90, 220, 0].repeat(100 * 80),
            width: 100,
            height: 80,
            x_px: 10,
            y_px: 20,
            w_px: 100,
            h_px: 80,
            pid: 999999,
            is_maximized: false,
            seq: 3,
        };
        let mut cache = GenieSnapshotCache::new(4, 4 * 1024 * 1024, None);
        cache.insert_pre_capture(555, small_snap);
        let peeked = cache.load_preview(555).expect("read-only preview hit");
        let (sw, sh, srgba) =
            downscale_bgra_to_rgba_thumbnail(&peeked, 220, 140).expect("small thumbnail");
        assert_eq!((sw, sh), (100, 80));
        assert_eq!(&srgba[0..4], &[220, 90, 15, 255]);
    }

    #[test]
    fn print_window_buffer_content_detection_rejects_zero_and_black_dx12_frames() {
        let raw_w = 100usize;
        let raw_h = 80usize;

        // 1. UIPI-blocked elevated window: untouched all-zero DIB buffer -> rejected.
        let zeros = vec![0u8; raw_w * raw_h * 4];
        assert!(!print_window_buffer_has_visible_content(
            &zeros, raw_w, 10, 10, 80, 60
        ));

        // 2. DX12 / GPUI DirectComposition black PrintWindow frame (opaque alpha=255, RGB=0) -> rejected.
        let opaque_black = [0u8, 0, 0, 255].repeat(raw_w * raw_h);
        assert!(!print_window_buffer_has_visible_content(
            &opaque_black,
            raw_w,
            10,
            10,
            80,
            60
        ));

        // 3. Near-black RGB (<16) or bright pixels strictly outside the crop rect -> rejected.
        let mut outside_only = [8u8, 10, 12, 255].repeat(raw_w * raw_h);
        for y in 0..10 {
            for x in 0..raw_w {
                let idx = (y * raw_w + x) * 4;
                outside_only[idx..idx + 4].copy_from_slice(&[240, 240, 240, 255]);
            }
        }
        assert!(!print_window_buffer_has_visible_content(
            &outside_only,
            raw_w,
            10,
            10,
            80,
            60
        ));

        // 4. Real UI content (> 1% lit pixels inside crop rect) -> accepted.
        let mut real_ui = opaque_black;
        for y in 20..35 {
            for x in 20..60 {
                let idx = (y * raw_w + x) * 4;
                real_ui[idx..idx + 4].copy_from_slice(&[64, 128, 220, 255]);
            }
        }
        assert!(print_window_buffer_has_visible_content(
            &real_ui, raw_w, 10, 10, 80, 60
        ));
    }

    #[test]
    fn capture_screen_rect_bgra_grabs_opaque_desktop_pixels_and_respects_dimensions() {
        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let screen_dc = OwnedScreenDc::acquire().expect("acquire screen DC");

        // Paint a deterministic 128x96 BGRA source DIB (alpha=0) into a compatible memory DC so
        // both 1:1 BitBlt and HALFTONE StretchBlt work deterministically even in non-interactive
        // / headless CI window stations where `BitBlt` from `GetDC(None)` returns ERROR_INVALID_HANDLE.
        let src_dc = OwnedCompatDc::create_compatible(Some(screen_dc.0)).expect("src compat dc");
        let src_bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 128,
                biHeight: -96,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut src_bits = std::ptr::null_mut();
        let src_bmp = OwnedHBitmap(
            unsafe {
                CreateDIBSection(
                    Some(screen_dc.0),
                    &src_bmi,
                    DIB_RGB_COLORS,
                    &mut src_bits,
                    None,
                    0,
                )
            }
            .expect("create source DIB"),
        );
        assert!(!src_bits.is_null());
        unsafe {
            let slice = std::slice::from_raw_parts_mut(src_bits as *mut u8, 128 * 96 * 4);
            for px in slice.as_chunks_mut::<4>().0 {
                px.copy_from_slice(&[40, 120, 200, 0]);
            }
            let _selected = SelectedGdiObject::select(&src_dc, src_bmp.0.into());
            let rect = RECT {
                left: 0,
                top: 0,
                right: 128,
                bottom: 96,
            };
            let exact = capture_dc_rect_bgra(src_dc.0, rect, 128, 96).expect("1:1 BitBlt capture");
            assert_eq!(exact.len(), 128 * 96 * 4);
            assert!(exact.as_chunks::<4>().0.iter().all(|px| *px == [40, 120, 200, 255]));

            let scaled = capture_dc_rect_bgra(src_dc.0, rect, 64, 48)
                .expect("HALFTONE StretchBlt capture");
            assert_eq!(scaled.len(), 64 * 48 * 4);
            assert!(scaled.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
            assert_eq!(&scaled[0..4], &[40, 120, 200, 255]);
        }

        // Live screen-DC path must never panic or leak GDI handles; if the current desktop permits
        // screen BitBlt, verify dimensions and stamped opaque alpha.
        if let Some(live) = capture_screen_rect_bgra(
            &screen_dc,
            RECT {
                left: 0,
                top: 0,
                right: 64,
                bottom: 48,
            },
            64,
            48,
        ) {
            assert_eq!(live.len(), 64 * 48 * 4);
            assert!(live.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
        }
    }

    #[test]
    fn genie_hook_worker_bypasses_all_captures_and_triggers_when_animations_disabled() {
        struct MockHookOps {
            hit_test_calls: usize,
            capture_calls: usize,
            up_check_calls: usize,
            eligible_root_calls: usize,
        }

        impl GenieHookWorkerOps for MockHookOps {
            fn hit_test_min_button_root(&mut self, _x: i32, _y: i32) -> Option<isize> {
                self.hit_test_calls += 1;
                Some(0x1234)
            }

            fn capture_bgra(&mut self, _hwnd: isize) -> Option<WindowBgraSnapshot> {
                self.capture_calls += 1;
                Some(WindowBgraSnapshot {
                    bgra: vec![255; 16],
                    width: 2,
                    height: 2,
                    x_px: 0,
                    y_px: 0,
                    w_px: 200,
                    h_px: 100,
                    pid: 42,
                    is_maximized: false,
                    seq: 1,
                })
            }

            fn is_min_button_or_iconic(&mut self, _hwnd: isize, _x: i32, _y: i32) -> bool {
                self.up_check_calls += 1;
                true
            }

            fn is_eligible_root(&mut self, _hwnd: isize) -> bool {
                self.eligible_root_calls += 1;
                true
            }
        }

        let disabled = Arc::new(AtomicBool::new(true));
        let mut core = GenieHookWorkerCore::new(Arc::clone(&disabled));
        let mut ops = MockHookOps {
            hit_test_calls: 0,
            capture_calls: 0,
            up_check_calls: 0,
            eligible_root_calls: 0,
        };
        let triggers = Arc::new(std::sync::Mutex::new(Vec::<isize>::new()));
        let triggers_cb = Arc::clone(&triggers);
        let on_min = move |t: GenieMinimizeTrigger| {
            triggers_cb.lock().unwrap().push(t.hwnd);
        };

        let t0 = Instant::now();
        // 1. While animations_disabled == true: Down, Up, and WinEventMinimizeStart perform ZERO
        //    hit-tests, ZERO PrintWindow/BitBlt captures, and ZERO overlay triggers.
        assert!(core.handle_event(HookMouseEvent::Down(100, 12), t0, &mut ops, &on_min));
        assert!(core.handle_event(HookMouseEvent::Up(100, 12), t0, &mut ops, &on_min));
        assert!(core.handle_event(
            HookMouseEvent::WinEventMinimizeStart(0x5678),
            t0,
            &mut ops,
            &on_min
        ));
        assert_eq!(ops.hit_test_calls, 0);
        assert_eq!(ops.capture_calls, 0);
        assert_eq!(ops.up_check_calls, 0);
        assert_eq!(ops.eligible_root_calls, 0);
        assert!(triggers.lock().unwrap().is_empty());

        // 2. If animations become disabled mid-click (after Down, before Up), Up clears armed state
        //    and emits zero trigger.
        disabled.store(false, Ordering::Release);
        assert!(core.handle_event(HookMouseEvent::Down(100, 12), t0, &mut ops, &on_min));
        assert_eq!(ops.capture_calls, 1);
        disabled.store(true, Ordering::Release);
        assert!(core.handle_event(HookMouseEvent::Up(100, 12), t0, &mut ops, &on_min));
        assert_eq!(ops.up_check_calls, 0);
        assert!(triggers.lock().unwrap().is_empty());

        // 3. Re-enabling animations restores normal capture & trigger behavior.
        disabled.store(false, Ordering::Release);
        assert!(core.handle_event(HookMouseEvent::Down(100, 12), t0, &mut ops, &on_min));
        assert!(core.handle_event(HookMouseEvent::Up(100, 12), t0, &mut ops, &on_min));
        assert_eq!(ops.capture_calls, 2);
        assert_eq!(ops.up_check_calls, 1);
        assert_eq!(*triggers.lock().unwrap(), vec![0x1234]);
    }
}
