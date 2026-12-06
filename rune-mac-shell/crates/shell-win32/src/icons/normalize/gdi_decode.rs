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

pub(in crate::icons) fn read_hbitmap_bgra(
    hdc: HDC,
    hbitmap: HBITMAP,
) -> Result<(u32, u32, Vec<u8>)> {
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

    Ok((width, height, bgra))
}
