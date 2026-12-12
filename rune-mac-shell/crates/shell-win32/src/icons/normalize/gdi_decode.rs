use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, GdiFlush,
    GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, HICON};

use crate::raii::{OwnedCompatDc, OwnedHBitmap, OwnedScreenDc};
use crate::{Result, ShellWin32Error};

use super::types_and_scaling::{IconRgba, pad_rgba_to_square};

/// Converts top-down 32bpp `BGRA` pixels into **premultiplied `RGBA8`**.
///
/// Handles legacy icons whose alpha channel is all zero:
/// - If `mask_bgra` (from `GetIconInfo`'s `hbmMask`) is provided, black mask pixels are
///   treated as opaque (`alpha = 255`) and non-black mask pixels as transparent (`alpha = 0`).
/// - Otherwise, non-black RGB pixels are promoted to `alpha = 255` and pure-black pixels
///   remain transparent (`alpha = 0`), preventing solid black squares.
pub fn bgra_to_premultiplied_rgba(bgra: &[u8], mask_bgra: Option<&[u8]>) -> Vec<u8> {
    let pixels = bgra.as_chunks::<4>().0;
    let mut out = Vec::with_capacity(pixels.len() * 4);

    let has_any_alpha = pixels.iter().any(|px| px[3] != 0);

    if has_any_alpha {
        for &[b, g, r, a] in pixels {
            if a == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else if a == 255 {
                out.extend_from_slice(&[r, g, b, 255]);
            } else {
                let a16 = a as u16;
                let r_pm = ((r as u16 * a16 + 127) / 255) as u8;
                let g_pm = ((g as u16 * a16 + 127) / 255) as u8;
                let b_pm = ((b as u16 * a16 + 127) / 255) as u8;
                out.extend_from_slice(&[r_pm, g_pm, b_pm, a]);
            }
        }
    } else if let Some(mask) = mask_bgra {
        for (&[b, g, r, _], &m) in pixels.iter().zip(mask.as_chunks::<4>().0.iter()) {
            // In Win32 icon masks, 0 (black) = opaque foreground, non-zero (white) = transparent.
            let opaque = m[0] == 0 && m[1] == 0 && m[2] == 0;
            if opaque {
                out.extend_from_slice(&[r, g, b, 255]);
            } else {
                out.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    } else {
        for &[b, g, r, _] in pixels {
            if r == 0 && g == 0 && b == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                out.extend_from_slice(&[r, g, b, 255]);
            }
        }
    }

    out
}

/// Computes exact **premultiplied `RGBA8`** pixels from two top-down 32bpp `BGRA` renders of
/// the same `HICON`: `black_bgra` drawn onto pure black (`#000000`) and `white_bgra` drawn onto
/// pure white (`#FFFFFF`).
///
/// Over white, GDI writes `cw = fg_premul + (255 - a)`, while over black it writes `cb = fg_premul`,
/// recovering exact per-pixel alpha `a = 255 - max(rw - rb, gw - gb, bw - bb)` even for
/// legacy XOR/AND masked icons and dark black glyphs.
pub fn decode_dual_bg_premultiplied_rgba(black_bgra: &[u8], white_bgra: &[u8]) -> Vec<u8> {
    let pixel_count = black_bgra.len().min(white_bgra.len()) / 4;
    let mut out = Vec::with_capacity(pixel_count * 4);
    for (cb, cw) in black_bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(white_bgra.as_chunks::<4>().0.iter())
    {
        let diff_b = cw[0].saturating_sub(cb[0]);
        let diff_g = cw[1].saturating_sub(cb[1]);
        let diff_r = cw[2].saturating_sub(cb[2]);
        let transparency = diff_b.max(diff_g).max(diff_r);
        let a = 255u8.saturating_sub(transparency);
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            out.extend_from_slice(&[cb[2].min(a), cb[1].min(a), cb[0].min(a), a]);
        }
    }
    out
}

struct SelectedDib {
    _bmp: OwnedHBitmap,
    dc: OwnedCompatDc,
    prev: HGDIOBJ,
    bits_ptr: *mut u8,
    byte_len: usize,
}

impl SelectedDib {
    fn create_top_down_32bpp(
        screen_dc: HDC,
        width: u32,
        height: u32,
        fill_byte: u8,
    ) -> Result<Self> {
        let dc = OwnedCompatDc::create_compatible(Some(screen_dc))?;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut raw_ptr: *mut c_void = std::ptr::null_mut();
        let hbm = unsafe { CreateDIBSection(Some(dc.0), &bmi, DIB_RGB_COLORS, &mut raw_ptr, None, 0) }
            .map_err(|e| ShellWin32Error::win32("CreateDIBSection", e))?;
        if hbm.0.is_null() || raw_ptr.is_null() {
            return Err(ShellWin32Error::InvalidState(
                "CreateDIBSection returned null buffer".into(),
            ));
        }
        let _bmp = OwnedHBitmap(hbm);
        let byte_len = (width as usize) * (height as usize) * 4;
        let bits_ptr = raw_ptr as *mut u8;
        unsafe {
            std::ptr::write_bytes(bits_ptr, fill_byte, byte_len);
        }
        let prev = unsafe { SelectObject(dc.0, HGDIOBJ(hbm.0)) };
        Ok(Self {
            _bmp,
            dc,
            prev,
            bits_ptr,
            byte_len,
        })
    }

    fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.bits_ptr, self.byte_len) }
    }
}

impl Drop for SelectedDib {
    fn drop(&mut self) {
        if !self.dc.0.0.is_null() && !self.prev.0.is_null() {
            unsafe {
                let _ = SelectObject(self.dc.0, self.prev);
            }
        }
    }
}

/// Renders `hicon` at `target_px x target_px` onto pure-black and pure-white 32bpp DIBs via
/// `DrawIconEx(..., DI_NORMAL)` to reconstruct exact premultiplied `RGBA8` pixels for legacy
/// masked or zero-alpha icons.
pub(in crate::icons) fn hicon_to_rgba_dual_bg(hicon: HICON, target_px: u32) -> Result<IconRgba> {
    if hicon.0.is_null() {
        return Err(ShellWin32Error::InvalidState("null HICON".into()));
    }
    let side = target_px.clamp(16, 256);
    let screen_dc = OwnedScreenDc::acquire()?;
    let black = SelectedDib::create_top_down_32bpp(screen_dc.0, side, side, 0x00)?;
    let white = SelectedDib::create_top_down_32bpp(screen_dc.0, side, side, 0xFF)?;

    let ok_black = unsafe {
        DrawIconEx(
            black.dc.0,
            0,
            0,
            hicon,
            side as i32,
            side as i32,
            0,
            None,
            DI_NORMAL,
        )
    };
    let ok_white = unsafe {
        DrawIconEx(
            white.dc.0,
            0,
            0,
            hicon,
            side as i32,
            side as i32,
            0,
            None,
            DI_NORMAL,
        )
    };
    unsafe {
        let _ = GdiFlush();
    }
    ok_black.map_err(|e| ShellWin32Error::win32("DrawIconEx(black)", e))?;
    ok_white.map_err(|e| ShellWin32Error::win32("DrawIconEx(white)", e))?;

    let pixels = decode_dual_bg_premultiplied_rgba(black.as_slice(), white.as_slice());
    Ok(pad_rgba_to_square(side, side, pixels))
}

/// Converts a 32bpp `BGRA` DIB returned by `IShellItemImageFactory::GetImage` into premultiplied
/// `RGBA8`:
/// 1. `GetImage` normally returns already-premultiplied `PARGB32` (`max(R,G,B) <= A`): when valid
///    translucent `PARGB32` is detected, swizzles `B <-> R` directly without double-premultiplying
///    translucent edges into dark halos.
/// 2. When `has_any_alpha == false`: `< 32bpp` source bitmaps (or bitmaps without pure-black outer
///    corners) are promoted as fully opaque (`alpha = 255`); on 32bpp zero-alpha bitmaps with black
///    outer corners, only border-connected exterior `[0,0,0,0]` background pixels become transparent
///    while interior pure-black strokes/glyphs/terminal backgrounds stay opaque `[0,0,0,255]`.
pub(crate) fn shell_item_bgra_to_premultiplied_rgba(
    width: u32,
    height: u32,
    bits_per_pixel: u16,
    bgra: &[u8],
) -> Vec<u8> {
    let pixels = bgra.as_chunks::<4>().0;
    let has_any_alpha = pixels.iter().any(|px| px[3] != 0);
    if has_any_alpha {
        let has_translucent = pixels.iter().any(|px| px[3] > 0 && px[3] < 255);
        let already_premultiplied =
            has_translucent && pixels.iter().all(|&[b, g, r, a]| b <= a && g <= a && r <= a);
        if already_premultiplied {
            let mut out = Vec::with_capacity(pixels.len() * 4);
            for &[b, g, r, a] in pixels {
                if a == 0 {
                    out.extend_from_slice(&[0, 0, 0, 0]);
                } else {
                    out.extend_from_slice(&[r, g, b, a]);
                }
            }
            return out;
        }
        return bgra_to_premultiplied_rgba(bgra, None);
    }

    let w = width as usize;
    let h = height as usize;
    if bits_per_pixel < 32 || w == 0 || h == 0 || pixels.len() != w * h {
        let mut out = Vec::with_capacity(pixels.len() * 4);
        for &[b, g, r, _] in pixels {
            out.extend_from_slice(&[r, g, b, 255]);
        }
        return out;
    }

    let is_zero_black = |idx: usize| -> bool {
        let px = pixels[idx];
        px[0] == 0 && px[1] == 0 && px[2] == 0
    };
    let corners = [0, w - 1, (h - 1) * w, h * w - 1];
    if !corners.iter().any(|&idx| is_zero_black(idx)) {
        let mut out = Vec::with_capacity(pixels.len() * 4);
        for &[b, g, r, _] in pixels {
            out.extend_from_slice(&[r, g, b, 255]);
        }
        return out;
    }

    // Flood-fill pure-black background strictly from outer perimeter pixels so enclosed interior
    // pure-black details (black outlines, text, console interiors) are preserved opaque.
    let mut exterior_transparent = vec![false; w * h];
    let mut queue = std::collections::VecDeque::new();
    let push_if_zero_black =
        |x: usize,
         y: usize,
         visited: &mut [bool],
         q: &mut std::collections::VecDeque<(usize, usize)>| {
            let idx = y * w + x;
            if !visited[idx] && is_zero_black(idx) {
                visited[idx] = true;
                q.push_back((x, y));
            }
        };
    for x in 0..w {
        push_if_zero_black(x, 0, &mut exterior_transparent, &mut queue);
        if h > 1 {
            push_if_zero_black(x, h - 1, &mut exterior_transparent, &mut queue);
        }
    }
    for y in 1..h.saturating_sub(1) {
        push_if_zero_black(0, y, &mut exterior_transparent, &mut queue);
        if w > 1 {
            push_if_zero_black(w - 1, y, &mut exterior_transparent, &mut queue);
        }
    }
    while let Some((x, y)) = queue.pop_front() {
        if x > 0 {
            push_if_zero_black(x - 1, y, &mut exterior_transparent, &mut queue);
        }
        if x + 1 < w {
            push_if_zero_black(x + 1, y, &mut exterior_transparent, &mut queue);
        }
        if y > 0 {
            push_if_zero_black(x, y - 1, &mut exterior_transparent, &mut queue);
        }
        if y + 1 < h {
            push_if_zero_black(x, y + 1, &mut exterior_transparent, &mut queue);
        }
    }

    let mut out = Vec::with_capacity(pixels.len() * 4);
    for (idx, &[b, g, r, _]) in pixels.iter().enumerate() {
        if exterior_transparent[idx] {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            out.extend_from_slice(&[r, g, b, 255]);
        }
    }
    out
}

pub(in crate::icons) fn read_hbitmap_bgra(
    hdc: HDC,
    hbitmap: HBITMAP,
) -> Result<(u32, u32, Vec<u8>)> {
    let (w, h, _bpp, bgra) = read_hbitmap_bgra_with_bpp(hdc, hbitmap)?;
    Ok((w, h, bgra))
}

pub(in crate::icons) fn read_hbitmap_bgra_with_bpp(
    hdc: HDC,
    hbitmap: HBITMAP,
) -> Result<(u32, u32, u16, Vec<u8>)> {
    let mut bmp = BITMAP::default();
    let got = unsafe {
        GetObjectW(
            HGDIOBJ(hbitmap.0),
            size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut BITMAP as *mut c_void),
        )
    };
    if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight == 0 {
        return Err(ShellWin32Error::InvalidState(
            "GetObjectW failed on HBITMAP".into(),
        ));
    }

    let width = bmp.bmWidth as u32;
    let height = bmp.bmHeight.unsigned_abs();
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // Top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
    let scanlines = unsafe {
        GetDIBits(
            hdc,
            hbitmap,
            0,
            height,
            Some(bgra.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if scanlines == 0 {
        return Err(ShellWin32Error::InvalidState(
            "GetDIBits returned 0 scanlines".into(),
        ));
    }

    Ok((width, height, bmp.bmBitsPixel, bgra))
}
