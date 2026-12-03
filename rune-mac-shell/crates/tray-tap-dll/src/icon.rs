//! In-process dual-backdrop `HICON` -> straight `RGBA8888` extraction (`<= 64x64`).
//!
//! Draws the caller-supplied `HICON` onto pure-black (`0x0000_0000`) and pure-white (`0x00FF_FFFF`)
//! 32bpp top-down DIB sections via `DrawIconEx(..., DI_NORMAL)` to accurately reconstruct per-pixel
//! alpha even for legacy 1-bit masked or zero-alpha GDI icons.
//!
//! **Invariant:** NEVER calls `DestroyIcon` on the external `HICON`.

use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, GdiFlush,
    GetObjectW, HBITMAP, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, HICON};

use crate::protocol::MAX_ICON_DIM;
use crate::raii::{OwnedBitmap, OwnedDc, OwnedIconInfo, SelectedObject};

const MIN_ICON_DIM: u16 = 16;
const DEFAULT_ICON_DIM: u16 = 32;

/// Extracted straight-alpha `RGBA8888` icon pixels (`width * height * 4` bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedIconRgba {
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}

/// Pure-Rust dual-backdrop alpha recovery from two top-down 32bpp GDI DIB renders (`[B, G, R, A]`):
/// - `black_bgra`: icon drawn over `0x0000_0000` (black, alpha 0)
/// - `white_bgra`: icon drawn over `0x00FF_FFFF` (white, alpha 0)
///
/// Returns straight (unpremultiplied) `RGBA8888` bytes, or `None` if all pixels are fully
/// transparent (`all(a == 0)`) or buffer lengths are invalid.
pub fn decode_dual_bg_straight_rgba(black_bgra: &[u8], white_bgra: &[u8]) -> Option<Vec<u8>> {
    if black_bgra.is_empty()
        || black_bgra.len() != white_bgra.len()
        || !black_bgra.len().is_multiple_of(4)
    {
        return None;
    }

    let (black_pixels, _) = black_bgra.as_chunks::<4>();
    let (white_pixels, _) = white_bgra.as_chunks::<4>();
    let has_native_alpha = black_pixels.iter().any(|px| px[3] != 0);
    let mut out = Vec::with_capacity(black_bgra.len());
    let mut any_visible = false;

    for (b_px, w_px) in black_pixels.iter().zip(white_pixels.iter()) {
        let (bb, bg, br, ba) = (b_px[0], b_px[1], b_px[2], b_px[3]);
        let (wb, wg, wr) = (w_px[0], w_px[1], w_px[2]);

        let dr = (255 - (wr as i32 - br as i32)).clamp(0, 255) as u8;
        let dg = (255 - (wg as i32 - bg as i32)).clamp(0, 255) as u8;
        let db = (255 - (wb as i32 - bb as i32)).clamp(0, 255) as u8;
        let a_diff = dr.max(dg).max(db);

        let a = if has_native_alpha && ba != 0 {
            ba
        } else {
            a_diff
        };

        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            any_visible = true;
            let a_u32 = a as u32;
            let r = (((br as u32) * 255 + (a_u32 / 2)) / a_u32).min(255) as u8;
            let g = (((bg as u32) * 255 + (a_u32 / 2)) / a_u32).min(255) as u8;
            let b = (((bb as u32) * 255 + (a_u32 / 2)) / a_u32).min(255) as u8;
            out.extend_from_slice(&[r, g, b, a]);
        }
    }

    if any_visible { Some(out) } else { None }
}

/// Extracts straight `RGBA8888` pixels from `raw_hicon` inside `explorer.exe`.
///
/// Must be called synchronously during `WM_COPYDATA` (before `DefSubclassProc`) while the source
/// `HICON` handle is guaranteed live. Never destroys `raw_hicon`.
pub fn extract_hicon_rgba(raw_hicon: i64) -> Option<ExtractedIconRgba> {
    if raw_hicon == 0 {
        return None;
    }
    let hicon = HICON(raw_hicon as isize as *mut c_void);
    let (width, height) = query_icon_dimensions(hicon);

    let dc = OwnedDc::create_compatible_screen()?;
    let black_bgra = render_icon_onto_bg(&dc, hicon, width, height, 0x0000_0000)?;
    let white_bgra = render_icon_onto_bg(&dc, hicon, width, height, 0x00FF_FFFF)?;
    let rgba = decode_dual_bg_straight_rgba(&black_bgra, &white_bgra)?;
    Some(ExtractedIconRgba {
        width,
        height,
        rgba,
    })
}

fn query_icon_dimensions(hicon: HICON) -> (u16, u16) {
    let Some(info) = OwnedIconInfo::from_hicon(hicon) else {
        return (DEFAULT_ICON_DIM, DEFAULT_ICON_DIM);
    };
    if let Some(color) = info.color.as_ref()
        && let Some((w, h)) = query_bitmap_size(color.raw(), false)
    {
        return clamp_icon_dims(w, h);
    }
    if let Some(mask) = info.mask.as_ref()
        && let Some((w, h)) = query_bitmap_size(mask.raw(), true)
    {
        return clamp_icon_dims(w, h);
    }
    (DEFAULT_ICON_DIM, DEFAULT_ICON_DIM)
}

fn query_bitmap_size(hbm: HBITMAP, is_monochrome_mask: bool) -> Option<(u32, u32)> {
    let mut bmp = BITMAP::default();
    let got = unsafe {
        GetObjectW(
            HGDIOBJ(hbm.0),
            size_of::<BITMAP>() as i32,
            Some((&mut bmp as *mut BITMAP).cast::<c_void>()),
        )
    };
    if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight == 0 {
        return None;
    }
    let w = bmp.bmWidth as u32;
    let raw_h = bmp.bmHeight.unsigned_abs();
    let h = if is_monochrome_mask {
        (raw_h / 2).max(1)
    } else {
        raw_h
    };
    Some((w, h))
}

fn clamp_icon_dims(raw_w: u32, raw_h: u32) -> (u16, u16) {
    if raw_w == 0 || raw_h == 0 {
        return (DEFAULT_ICON_DIM, DEFAULT_ICON_DIM);
    }
    let max_side = raw_w.max(raw_h);
    let (scaled_w, scaled_h) = if max_side > MAX_ICON_DIM as u32 {
        let w = (raw_w * (MAX_ICON_DIM as u32) / max_side).max(1);
        let h = (raw_h * (MAX_ICON_DIM as u32) / max_side).max(1);
        (w, h)
    } else {
        (raw_w, raw_h)
    };
    (
        (scaled_w as u16).clamp(MIN_ICON_DIM, MAX_ICON_DIM),
        (scaled_h as u16).clamp(MIN_ICON_DIM, MAX_ICON_DIM),
    )
}

fn render_icon_onto_bg(
    dc: &OwnedDc,
    hicon: HICON,
    width: u16,
    height: u16,
    fill_bg_u32: u32,
) -> Option<Vec<u8>> {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut raw_bits: *mut c_void = std::ptr::null_mut();
    let hbm_raw = unsafe {
        CreateDIBSection(
            Some(dc.raw()),
            &bmi,
            DIB_RGB_COLORS,
            &mut raw_bits,
            None,
            0,
        )
    }
    .ok()?;
    let bmp = OwnedBitmap::from_raw(hbm_raw)?;
    if raw_bits.is_null() {
        return None;
    }

    let pixel_count = (width as usize) * (height as usize);
    let byte_len = pixel_count * 4;
    // SAFETY: `CreateDIBSection` allocated `pixel_count` 32bpp pixels (4-byte aligned).
    unsafe {
        let u32_slice = std::slice::from_raw_parts_mut(raw_bits as *mut u32, pixel_count);
        u32_slice.fill(fill_bg_u32);
    }

    let _selected = SelectedObject::select(dc, HGDIOBJ(bmp.raw().0));
    unsafe {
        DrawIconEx(
            dc.raw(),
            0,
            0,
            hicon,
            width as i32,
            height as i32,
            0,
            None,
            DI_NORMAL,
        )
    }
    .ok()?;
    unsafe {
        let _ = GdiFlush();
    }

    // SAFETY: GDI drawing is flushed; `raw_bits` remains valid until `bmp` is dropped.
    let bytes = unsafe { std::slice::from_raw_parts(raw_bits as *const u8, byte_len) };
    Some(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{CreateIcon, DestroyIcon};

    #[test]
    fn dual_backdrop_recovers_legacy_mask_black_white_transparent_and_semi_alpha() {
        // 4 pixels in BGRA:
        // 0: fully transparent (black=[0,0,0,0], white=[255,255,255,0])
        // 1: opaque pure black (black=[0,0,0,0], white=[0,0,0,0])
        // 2: opaque pure white (black=[255,255,255,0], white=[255,255,255,0])
        // 3: 50% semi-transparent straight red (200, 0, 0, 128) -> premul (100, 0, 0)
        //    on black: [0, 0, 100, 0], on white: [127, 127, 227, 0]
        let black = [
            0u8, 0, 0, 0, // px0
            0, 0, 0, 0, // px1
            255, 255, 255, 0, // px2
            0, 0, 100, 0, // px3
        ];
        let white = [
            255u8, 255, 255, 0, // px0
            0, 0, 0, 0, // px1
            255, 255, 255, 0, // px2
            127, 127, 227, 0, // px3
        ];

        let rgba = decode_dual_bg_straight_rgba(&black, &white).expect("dual bg recovery");
        assert_eq!(&rgba[0..4], &[0, 0, 0, 0], "transparent pixel");
        assert_eq!(&rgba[4..8], &[0, 0, 0, 255], "opaque black preserved");
        assert_eq!(&rgba[8..12], &[255, 255, 255, 255], "opaque white preserved");
        assert_eq!(rgba[15], 128, "50% alpha recovered");
        assert!((rgba[12] as i32 - 200).abs() <= 1, "unpremultiplied red ~200, got {}", rgba[12]);
        assert_eq!(rgba[13], 0);
        assert_eq!(rgba[14], 0);
    }

    #[test]
    fn dual_backdrop_unpremultiplies_native_32bpp_alpha_and_rejects_all_transparent() {
        // Native alpha pixel: straight (100, 200, 50, 128) -> premul (50, 100, 25, 128) in BGRA
        let black = [25u8, 100, 50, 128, 0, 0, 0, 0];
        let white = [152u8, 227, 177, 128, 255, 255, 255, 0];
        let rgba = decode_dual_bg_straight_rgba(&black, &white).expect("native alpha");
        assert!((rgba[0] as i32 - 100).abs() <= 1);
        assert!((rgba[1] as i32 - 200).abs() <= 1);
        assert!((rgba[2] as i32 - 50).abs() <= 1);
        assert_eq!(rgba[3], 128);
        assert_eq!(&rgba[4..8], &[0, 0, 0, 0]);

        // All-transparent image must return None so we do not clobber existing icons.
        let empty_black = [0u8; 16];
        let empty_white = [255, 255, 255, 0, 255, 255, 255, 0, 255, 255, 255, 0, 255, 255, 255, 0];
        assert_eq!(decode_dual_bg_straight_rgba(&empty_black, &empty_white), None);
    }

    #[test]
    fn live_gdi_legacy_mask_hicon_extracts_opaque_black_without_destroying_hicon() {
        let mut and_bits = [0xFFu8; 32]; // all transparent (AND=1, XOR=0)
        let mut xor_bits = [0x00u8; 32];
        // (2, 2): opaque black (AND=0, XOR=0)
        and_bits[2 * 2] &= !(1 << (7 - 2));
        // (4, 4): opaque white (AND=0, XOR=1)
        and_bits[4 * 2] &= !(1 << (7 - 4));
        xor_bits[4 * 2] |= 1 << (7 - 4);

        let hicon = unsafe {
            CreateIcon(
                None,
                16,
                16,
                1,
                1,
                and_bits.as_ptr(),
                xor_bits.as_ptr(),
            )
        }
        .expect("CreateIcon");

        let extracted = extract_hicon_rgba(hicon.0 as isize as i64).expect("extract_hicon_rgba");
        assert_eq!(extracted.width, 16);
        assert_eq!(extracted.height, 16);
        assert_eq!(extracted.rgba.len(), 16 * 16 * 4);
        assert_eq!(&extracted.rgba[0..4], &[0, 0, 0, 0]);
        let blk_off = (2 * 16 + 2) * 4;
        assert_eq!(&extracted.rgba[blk_off..blk_off + 4], &[0, 0, 0, 255]);
        let wht_off = (4 * 16 + 4) * 4;
        assert_eq!(&extracted.rgba[wht_off..wht_off + 4], &[255, 255, 255, 255]);

        // Caller's HICON must still be live (not destroyed by extract_hicon_rgba).
        let second = extract_hicon_rgba(hicon.0 as isize as i64);
        assert!(second.is_some(), "source HICON must remain valid");
        unsafe {
            let _ = DestroyIcon(hicon);
        }
    }

    #[test]
    fn clamp_icon_dims_respects_16_to_64_bounds_and_aspect_ratio() {
        assert_eq!(clamp_icon_dims(0, 0), (32, 32));
        assert_eq!(clamp_icon_dims(16, 16), (16, 16));
        assert_eq!(clamp_icon_dims(32, 32), (32, 32));
        assert_eq!(clamp_icon_dims(128, 128), (64, 64));
        assert_eq!(clamp_icon_dims(128, 64), (64, 32));
        assert_eq!(clamp_icon_dims(8, 8), (16, 16));
    }
}
