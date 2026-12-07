use std::ffi::c_void;
use std::mem::size_of;
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateDIBSection, DIB_RGB_COLORS, GdiFlush,
    GetMonitorInfoW, HALFTONE, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, SRCCOPY, SetBrushOrgEx, SetStretchBltMode, StretchBlt,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDNEXT, GWL_EXSTYLE, GetForegroundWindow, GetSystemMetrics, GetTopWindow, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsHungAppWindow, IsIconic,
    IsWindow, IsWindowVisible, IsZoomed, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

use crate::raii::{OwnedCompatDc, OwnedHBitmap, OwnedScreenDc, SelectedGdiObject};

const MAX_SNAP_WIDTH_PX: u32 = 1280;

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
    /// [`super::query_resting_normal_rect_px`] sampled together with the pixels (`None` when the window
    /// was maximized / snapped or the source is unknown, e.g. disk cache). A later Genie session
    /// compares it with the live placement so a window moved after the capture is still met at
    /// its real restore position.
    pub normal_rect_px: Option<(i32, i32, i32, i32)>,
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
pub(super) fn compute_print_window_crop(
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
pub(super) fn print_window_buffer_has_visible_content(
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
pub(super) fn capture_dc_rect_bgra(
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
pub(super) fn capture_screen_rect_bgra(
    screen_dc: &OwnedScreenDc,
    vis_rc: RECT,
    dst_w: u32,
    dst_h: u32,
) -> Option<Vec<u8>> {
    capture_dc_rect_bgra(screen_dc.0, vis_rc, dst_w, dst_h)
}

struct CaptureWindowGeometry {
    raw_rc: RECT,
    vis_rc: RECT,
    normal_rect_px: Option<(i32, i32, i32, i32)>,
    is_maximized: bool,
    pid: u32,
    crop_x: i32,
    crop_y: i32,
    full_w: i32,
    full_h: i32,
    dst_w: u32,
    dst_h: u32,
}

fn resolve_capture_window_geometry(hwnd: HWND, hwnd_raw: isize) -> Option<CaptureWindowGeometry> {
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
        || !unsafe { IsWindowVisible(hwnd) }.as_bool()
        || unsafe { IsIconic(hwnd) }.as_bool()
        || unsafe { IsHungAppWindow(hwnd) }.as_bool()
    {
        return None;
    }

    let mut raw_rc = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut raw_rc) }.ok()?;
    let mut vis_rc = read_extended_frame_rect(hwnd)?;
    let normal_rect_px = super::query_resting_normal_rect_px(hwnd_raw);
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

    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }

    let vis_w_u32 = full_w as u32;
    let vis_h_u32 = full_h as u32;
    let dst_w = vis_w_u32.min(MAX_SNAP_WIDTH_PX);
    let dst_h =
        ((f64::from(vis_h_u32) * f64::from(dst_w) / f64::from(vis_w_u32)).round() as u32).max(1);

    Some(CaptureWindowGeometry {
        raw_rc,
        vis_rc,
        normal_rect_px,
        is_maximized,
        pid,
        crop_x,
        crop_y,
        full_w,
        full_h,
        dst_w,
        dst_h,
    })
}

fn copy_cropped_print_window_dib(
    screen_dc: &OwnedScreenDc,
    src_dc: &OwnedCompatDc,
    geo: &CaptureWindowGeometry,
) -> Option<Vec<u8>> {
    let vis_w_u32 = geo.full_w as u32;
    let vis_h_u32 = geo.full_h as u32;
    let dst_dc = OwnedCompatDc::create_compatible(Some(screen_dc.0)).ok()?;
    let dst_bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: geo.dst_w as i32,
            biHeight: -(geo.dst_h as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut dst_bits = std::ptr::null_mut();
    let dst_bmp_raw = unsafe {
        CreateDIBSection(
            Some(screen_dc.0),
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
    unsafe {
        if geo.dst_w == vis_w_u32 && geo.dst_h == vis_h_u32 {
            let _ = BitBlt(
                dst_dc.0,
                0,
                0,
                geo.dst_w as i32,
                geo.dst_h as i32,
                Some(src_dc.0),
                geo.crop_x,
                geo.crop_y,
                SRCCOPY,
            );
        } else {
            let _ = SetStretchBltMode(dst_dc.0, HALFTONE);
            let _ = SetBrushOrgEx(dst_dc.0, 0, 0, None);
            let _ = StretchBlt(
                dst_dc.0,
                0,
                0,
                geo.dst_w as i32,
                geo.dst_h as i32,
                Some(src_dc.0),
                geo.crop_x,
                geo.crop_y,
                geo.full_w,
                geo.full_h,
                SRCCOPY,
            );
        }
        let _ = GdiFlush();
        let byte_len = (geo.dst_w as usize) * (geo.dst_h as usize) * 4;
        let mut out = std::slice::from_raw_parts(dst_bits as *const u8, byte_len).to_vec();
        for px in out.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        Some(out)
    }
}

fn try_capture_print_window_bgra(
    hwnd: HWND,
    screen_dc: &OwnedScreenDc,
    geo: &CaptureWindowGeometry,
) -> Option<Vec<u8>> {
    let raw_w = (geo.raw_rc.right - geo.raw_rc.left) as u32;
    let raw_h = (geo.raw_rc.bottom - geo.raw_rc.top) as u32;
    let vis_w_u32 = geo.full_w as u32;
    let vis_h_u32 = geo.full_h as u32;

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
        // Re-validate liveness and responsiveness right before `PrintWindow` so closing or
        // hung target windows can never stall the capture thread.
        if !IsWindow(Some(hwnd)).as_bool()
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || IsHungAppWindow(hwnd).as_bool()
        {
            return None;
        }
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
            geo.crop_x as usize,
            geo.crop_y as usize,
            vis_w_u32 as usize,
            vis_h_u32 as usize,
        ) {
            return None;
        }

        if geo.crop_x == 0 && geo.crop_y == 0 && geo.dst_w == raw_w && geo.dst_h == raw_h {
            let mut out = raw_slice.to_vec();
            for px in out.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
            Some(out)
        } else {
            copy_cropped_print_window_dib(screen_dc, &src_dc, geo)
        }
    }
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
    let geo = resolve_capture_window_geometry(hwnd, hwnd_raw)?;
    let screen_dc = OwnedScreenDc::acquire().ok()?;
    let print_bgra = try_capture_print_window_bgra(hwnd, &screen_dc, &geo);

    let bgra = match print_bgra {
        Some(buf) => buf,
        None if is_window_visually_frontmost(hwnd, geo.vis_rc) => {
            capture_screen_rect_bgra(&screen_dc, geo.vis_rc, geo.dst_w, geo.dst_h)?
        }
        None => return None,
    };

    let now_seq = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(1);

    Some(WindowBgraSnapshot {
        bgra,
        width: geo.dst_w,
        height: geo.dst_h,
        x_px: geo.vis_rc.left,
        y_px: geo.vis_rc.top,
        w_px: geo.full_w,
        h_px: geo.full_h,
        pid: geo.pid,
        is_maximized: geo.is_maximized,
        seq: now_seq,
        normal_rect_px: geo.normal_rect_px,
    })
}
