//! High-DPI `256x256` Icon Extractor and thread-safe `IconCache`.
//!
//! Primary path: `SHCreateItemFromParsingName` -> `IShellItemImageFactory::GetImage`
//! (`SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY`) -> `GetDIBits` top-down 32bpp BGRA ->
//! premultiplied RGBA8.
//!
//! Shell-backed tiers (the same sources Explorer's Start menu / taskbar use):
//! `shell:AppsFolder\<AUMID>` via `IShellItemImageFactory` for any AppUserModelID (packaged or
//! desktop apps that registered an explicit AUMID through their Start-menu shortcut).
//!
//! Fallback path: `SendMessageTimeoutW(WM_GETICON, ICON_BIG / ICON_SMALL2 / ICON_SMALL)` ->
//! `InternalGetWindowIcon` (message-free, UIPI-proof for elevated windows) ->
//! `GetClassLongPtrW(GCLP_HICON / GCLP_HICONSM)` -> `GetIconInfo` + `GetDIBits` with full
//! RAII GDI object cleanup (zero handle leaks).

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, GdiFlush,
    GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory, IWICPalette,
    IWICStream, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES, GetFileAttributesW,
    INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::PropertiesSystem::{GPS_DEFAULT, IPropertyStore};
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FileOpenDialog,
    IFileOpenDialog, IShellItem2, IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName,
    SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW, SIGDN_FILESYSPATH,
    SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DI_NORMAL, DrawIconEx, GCLP_HICON, GCLP_HICONSM, GetClassLongPtrW, HICON, ICON_BIG,
    ICON_SMALL, ICON_SMALL2, PrivateExtractIconsW, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
    WM_GETICON,
};
use windows::core::{HSTRING, Interface, w};

use crate::raii::{
    OwnedCoTaskMemPwstr, OwnedCompatDc, OwnedHBitmap, OwnedHIcon, OwnedIconInfo, OwnedScreenDc,
    open_reparse_point_handle,
};

/// `user32!InternalGetWindowIcon`: reads the icon a window set via `WM_SETICON` (falling back to
/// its class icon) straight from win32k without sending a message, so it works for hung and
/// elevated (UIPI-protected) windows. The returned `HICON` is a copy owned by the caller.
/// Not present in `user32.lib`, so it is resolved at runtime.
type InternalGetWindowIconFn = unsafe extern "system" fn(HWND, u32) -> HICON;

fn internal_get_window_icon_fn() -> Option<InternalGetWindowIconFn> {
    static FN: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    let addr = *FN.get_or_init(|| unsafe {
        let module = GetModuleHandleW(windows::core::w!("user32.dll")).ok()?;
        GetProcAddress(module, windows::core::s!("InternalGetWindowIcon")).map(|f| f as usize)
    });
    // SAFETY: the address was produced by `GetProcAddress` for an export with this exact
    // `HICON WINAPI InternalGetWindowIcon(HWND, UINT)` signature.
    addr.map(|a| unsafe { std::mem::transmute::<usize, InternalGetWindowIconFn>(a) })
}
use crate::{
    ComGuard, DockAppEntry, PKEY_APP_USER_MODEL_ID, PKEY_APP_USER_MODEL_PACKAGE_INSTALL_PATH,
    PKEY_TILE_SMALL_LOGO_PATH, Result, ShellWin32Error, utf16_slice_to_string,
};

/// Default High-DPI icon extraction resolution (`256x256`).
pub const DEFAULT_ICON_SIZE: u32 = 256;
/// Tiered Dock icon extraction resolution (`256x256` RGBA so full `256 -> 128 -> 64 -> 32 -> ... -> 1`
/// linear-light premultiplied mipmap chains eliminate upscaling blur and scaling shimmer at 4K/HiDPI).
pub const DOCK_ICON_SIZE: u32 = 256;
/// Tiered Spotlight search result icon extraction resolution (`64x64` RGBA = 16 KB/icon).
pub const SPOTLIGHT_ICON_SIZE: u32 = 64;
/// Global continuous superellipse exponent matching `SQUIRCLE_EXPONENT` in `docs/MACOS_DESIGN_BASELINE.md`.
pub const SQUIRCLE_EXPONENT: f32 = 4.0;
/// Maximum timeout in milliseconds for cross-process `SendMessageTimeoutW(WM_GETICON, ...)`.
/// Strictly `<= 40 ms` with `SMTO_ABORTIFHUNG` so unresponsive windows never stall icon extraction.
pub const WM_GETICON_TIMEOUT_MS: u32 = 40;
/// Default resolution (`128x128`) for the built-in procedural Frame-0 placeholder icons.
pub const DEFAULT_PLACEHOLDER_ICON_SIZE: u32 = 128;

/// Premultiplied RGBA8 icon bitmap ready for GPU texture upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconRgba {
    pub width: u32,
    pub height: u32,
    /// Premultiplied RGBA8 pixels (`width * height * 4` bytes).
    pub pixels: Vec<u8>,
}

/// Already-normalized **straight-alpha** sRGB RGBA8 icon bitmap ready for direct GPU upload
/// (`load_straight_rgba` / `rune::ImageCache::rgba_into`) and zero-decode binary disk caching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StraightIconRgba {
    pub width: u32,
    pub height: u32,
    /// Straight-alpha RGBA8 pixels (`width * height * 4` bytes).
    pub pixels: Vec<u8>,
}

impl StraightIconRgba {
    /// Converts a premultiplied [`IconRgba`] into straight-alpha sRGB RGBA8.
    pub fn from_premultiplied(icon: &IconRgba) -> Self {
        Self {
            width: icon.width,
            height: icon.height,
            pixels: icon.to_straight_rgba(),
        }
    }

    /// Converts these straight-alpha RGBA8 pixels back into premultiplied [`IconRgba`].
    pub fn to_premultiplied(&self) -> IconRgba {
        IconRgba::from_straight_rgba(self.width, self.height, &self.pixels)
    }
}

impl IconRgba {
    /// Converts straight-alpha sRGB RGBA8 pixels into premultiplied [`IconRgba`].
    pub fn from_straight_rgba(width: u32, height: u32, straight: &[u8]) -> Self {
        let mut pixels = Vec::with_capacity(straight.len());
        for &[r, g, b, a] in straight.as_chunks::<4>().0 {
            if a == 0 {
                pixels.extend_from_slice(&[0, 0, 0, 0]);
            } else if a == 255 {
                pixels.extend_from_slice(&[r, g, b, 255]);
            } else {
                let a16 = a as u16;
                let rp = ((r as u16 * a16 + 127) / 255) as u8;
                let gp = ((g as u16 * a16 + 127) / 255) as u8;
                let bp = ((b as u16 * a16 + 127) / 255) as u8;
                pixels.extend_from_slice(&[rp, gp, bp, a]);
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Returns a square `side x side` (`side = max(width, height)`) icon with the source bitmap
    /// centered at its exact 1:1 original aspect ratio on a fully transparent RGBA canvas.
    ///
    /// Already-square icons are returned untouched with zero reallocation.
    pub fn pad_to_square(self) -> Self {
        pad_rgba_to_square(self.width, self.height, self.pixels)
    }

    /// Converts premultiplied RGBA8 pixels to straight-alpha sRGB RGBA8, suitable for
    /// APIs that expect unpremultiplied input (such as Rune's `Pixels::set` / `ImageCache::rgba`).
    pub fn to_straight_rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixels.len());
        for &[r, g, b, a] in self.pixels.as_chunks::<4>().0 {
            if a == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else if a == 255 {
                out.extend_from_slice(&[r, g, b, 255]);
            } else {
                let a32 = a as u32;
                let half = a32 / 2;
                let rs = ((r as u32 * 255 + half) / a32).min(255) as u8;
                let gs = ((g as u32 * 255 + half) / a32).min(255) as u8;
                let bs = ((b as u32 * 255 + half) / a32).min(255) as u8;
                out.extend_from_slice(&[rs, gs, bs, a]);
            }
        }
        out
    }
}

/// Ultra-fast pure-integer `2x2` box-average downsampling pass (`((a + b + c + d + 2) >> 2)`).
///
/// Halves `(width, height)` to `((width / 2).max(1), (height / 2).max(1))` in `< 0.05 ms` for a
/// `256x256` icon while mathematically preserving premultiplied alpha invariants (`r, g, b <= a`).
pub fn downscale_2x2_box_rgba(width: u32, height: u32, pixels: &[u8]) -> IconRgba {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(pixels.len()) {
        return IconRgba {
            width,
            height,
            pixels: pixels.to_vec(),
        };
    }

    let dst_w = (width / 2).max(1);
    let dst_h = (height / 2).max(1);
    let dst_row_stride = (dst_w as usize) * 4;
    let src_row_stride = (width as usize) * 4;
    let mut out = vec![0u8; dst_row_stride * (dst_h as usize)];

    if width >= 2 && height >= 2 && width.is_multiple_of(2) && height.is_multiple_of(2) {
        for dy in 0..dst_h as usize {
            let r0 = &pixels[(dy * 2) * src_row_stride..(dy * 2 + 1) * src_row_stride];
            let r1 = &pixels[(dy * 2 + 1) * src_row_stride..(dy * 2 + 2) * src_row_stride];
            let dst_row = &mut out[dy * dst_row_stride..(dy + 1) * dst_row_stride];
            for ((p0, p1), dst) in r0
                .as_chunks::<8>()
                .0
                .iter()
                .zip(r1.as_chunks::<8>().0.iter())
                .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = ((p0[0] as u16 + p0[4] as u16 + p1[0] as u16 + p1[4] as u16 + 2) >> 2)
                    as u8;
                dst[1] = ((p0[1] as u16 + p0[5] as u16 + p1[1] as u16 + p1[5] as u16 + 2) >> 2)
                    as u8;
                dst[2] = ((p0[2] as u16 + p0[6] as u16 + p1[2] as u16 + p1[6] as u16 + 2) >> 2)
                    as u8;
                dst[3] = ((p0[3] as u16 + p0[7] as u16 + p1[3] as u16 + p1[7] as u16 + 2) >> 2)
                    as u8;
            }
        }
    } else {
        let max_sx = (width - 1) as usize;
        let max_sy = (height - 1) as usize;
        for dy in 0..dst_h as usize {
            let sy0 = (dy * 2).min(max_sy);
            let sy1 = (sy0 + 1).min(max_sy);
            let r0 = &pixels[sy0 * src_row_stride..(sy0 + 1) * src_row_stride];
            let r1 = &pixels[sy1 * src_row_stride..(sy1 + 1) * src_row_stride];
            let dst_row = &mut out[dy * dst_row_stride..(dy + 1) * dst_row_stride];
            for dx in 0..dst_w as usize {
                let sx0 = (dx * 2).min(max_sx) * 4;
                let sx1 = ((dx * 2 + 1).min(max_sx)) * 4;
                let di = dx * 4;
                for c in 0..4 {
                    let sum = r0[sx0 + c] as u16
                        + r0[sx1 + c] as u16
                        + r1[sx0 + c] as u16
                        + r1[sx1 + c] as u16;
                    dst_row[di + c] = ((sum + 2) >> 2) as u8;
                }
            }
        }
    }

    IconRgba {
        width: dst_w,
        height: dst_h,
        pixels: out,
    }
}

/// Fast integer icon downscaler: applies repeated `2x2` integer box-average passes (`< 0.1 ms`)
/// for every factor-of-2 reduction and a single fixed-point `8.8` integer bilinear pass only when
/// a non-power-of-two remainder (`1.0 < ratio < 2.0`) remains.
///
/// Returns `icon` untouched with zero allocation if it already fits within `max_side x max_side`.
pub fn downscale_icon_rgba_fast(icon: IconRgba, max_side: u32) -> IconRgba {
    if max_side == 0 || icon.width == 0 || icon.height == 0 {
        return icon;
    }
    if icon.width <= max_side && icon.height <= max_side {
        return icon;
    }
    let expected = (icon.width as usize)
        .checked_mul(icon.height as usize)
        .and_then(|n| n.checked_mul(4));
    if expected != Some(icon.pixels.len()) {
        return icon;
    }

    let (dst_w, dst_h) = if icon.width >= icon.height {
        let h = ((icon.height as u64 * max_side as u64 + (icon.width as u64 / 2))
            / icon.width as u64)
            .max(1) as u32;
        (max_side, h)
    } else {
        let w = ((icon.width as u64 * max_side as u64 + (icon.height as u64 / 2))
            / icon.height as u64)
            .max(1) as u32;
        (w, max_side)
    };

    let mut cur = icon;
    while cur.width >= dst_w.saturating_mul(2) && cur.height >= dst_h.saturating_mul(2) {
        cur = downscale_2x2_box_rgba(cur.width, cur.height, &cur.pixels);
    }

    if cur.width == dst_w && cur.height == dst_h {
        return cur;
    }

    // Remainder ratio strictly in `(1.0, 2.0)`: pure integer 8.8 fixed-point bilinear pass.
    let src_w = cur.width as usize;
    let src_h = cur.height as usize;
    let max_x_fp = ((src_w - 1) as u64) << 8;
    let max_y_fp = ((src_h - 1) as u64) << 8;

    let x_lut: Vec<(usize, usize, u32, u32)> = (0..dst_w as usize)
        .map(|dx| {
            let num = (2 * dx as u64 + 1) * (src_w as u64) * 128;
            let fp = (num / dst_w as u64).saturating_sub(128).min(max_x_fp);
            let x0 = (fp >> 8) as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = (fp & 255) as u32;
            (x0 * 4, x1 * 4, 256 - fx, fx)
        })
        .collect();

    let src_row_stride = src_w * 4;
    let dst_row_stride = (dst_w as usize) * 4;
    let mut out = vec![0u8; dst_row_stride * (dst_h as usize)];

    for dy in 0..dst_h as usize {
        let num = (2 * dy as u64 + 1) * (src_h as u64) * 128;
        let fp = (num / dst_h as u64).saturating_sub(128).min(max_y_fp);
        let y0 = (fp >> 8) as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = (fp & 255) as u32;
        let inv_fy = 256 - fy;

        let r0 = &cur.pixels[y0 * src_row_stride..(y0 + 1) * src_row_stride];
        let r1 = &cur.pixels[y1 * src_row_stride..(y1 + 1) * src_row_stride];
        let dst_row = &mut out[dy * dst_row_stride..(dy + 1) * dst_row_stride];

        for (dx, &(x0b, x1b, inv_fx, fx)) in x_lut.iter().enumerate() {
            let w00 = inv_fx * inv_fy;
            let w10 = fx * inv_fy;
            let w01 = inv_fx * fy;
            let w11 = fx * fy;
            let di = dx * 4;
            for c in 0..4 {
                let sum = r0[x0b + c] as u32 * w00
                    + r0[x1b + c] as u32 * w10
                    + r1[x0b + c] as u32 * w01
                    + r1[x1b + c] as u32 * w11;
                dst_row[di + c] = ((sum + 32_768) >> 16) as u8;
            }
        }
    }

    IconRgba {
        width: dst_w,
        height: dst_h,
        pixels: out,
    }
}

/// Pads any non-square RGBA8 bitmap (`width != height`) centered onto a square
/// `max(width, height) x max(width, height)` fully transparent (`[0, 0, 0, 0]`) canvas at its
/// exact 1:1 original aspect ratio without any stretching or resampling.
///
/// Works identically for premultiplied RGBA8 and straight-alpha RGBA8 because transparent padding
/// `[0, 0, 0, 0]` is identical in both representations.
pub fn pad_rgba_to_square(width: u32, height: u32, pixels: Vec<u8>) -> IconRgba {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || width == height || expected != Some(pixels.len()) {
        return IconRgba {
            width,
            height,
            pixels,
        };
    }

    let side = width.max(height);
    let side_usize = side as usize;
    let w_usize = width as usize;
    let offset_x = ((side - width) / 2) as usize;
    let offset_y = ((side - height) / 2) as usize;
    let row_bytes = w_usize * 4;

    let mut canvas = vec![0u8; side_usize * side_usize * 4];
    for y in 0..height as usize {
        let src_start = y * row_bytes;
        let dst_start = ((y + offset_y) * side_usize + offset_x) * 4;
        canvas[dst_start..dst_start + row_bytes]
            .copy_from_slice(&pixels[src_start..src_start + row_bytes]);
    }

    IconRgba {
        width: side,
        height: side,
        pixels: canvas,
    }
}

const NORMALIZE_CANVAS_PX: u32 = DEFAULT_ICON_SIZE; // 256
const NORMALIZE_SQUIRCLE_BOX_PX: u32 = 224; // 224x224 centered inside 256x256 (16px outer margin)
const NORMALIZE_SMALL_GLYPH_MAX_PX: u32 = 148; // ~66.07% of 224px plate (within 64%~68%, >= 140px)
const NORMALIZE_OPAQUE_ALPHA_THRESHOLD: u8 = 16;

#[inline]
fn lanczos3_weight(x: f32) -> f32 {
    let ax = x.abs();
    if ax < 1e-6 {
        1.0
    } else if ax >= 3.0 {
        0.0
    } else {
        let px = std::f32::consts::PI * ax;
        let px3 = px / 3.0;
        (px.sin() / px) * (px3.sin() / px3)
    }
}

/// High-quality 2-pass separable Lanczos3 resampler operating strictly in premultiplied RGBA
/// float space (`[r_pm, g_pm, b_pm, a]` with `a in 0..=1`, `rgb_pm in 0..=a`) over `bbox`,
/// eliminating dark fringes on transparent boundaries and ringing overshoots.
fn resample_bbox_premul_lanczos3(
    pixels: &[u8],
    src_w: u32,
    bbox: PixelBBox,
    dst_w: u32,
    dst_h: u32,
) -> Vec<[f32; 4]> {
    let bw = (bbox.max_x - bbox.min_x + 1) as usize;
    let bh = (bbox.max_y - bbox.min_y + 1) as usize;
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    let sw = src_w as usize;

    // Exact 1:1 identity fast-path (preserves pixel-exact bitmaps with zero resampling blur).
    if bw == dw && bh == dh {
        let mut out = vec![[0.0f32; 4]; dw * dh];
        for y in 0..bh {
            let src_row = ((bbox.min_y as usize + y) * sw + bbox.min_x as usize) * 4;
            let dst_row = y * dw;
            for x in 0..bw {
                let si = src_row + x * 4;
                let a = pixels[si + 3] as f32 / 255.0;
                out[dst_row + x] = [
                    (pixels[si] as f32 / 255.0).min(a),
                    (pixels[si + 1] as f32 / 255.0).min(a),
                    (pixels[si + 2] as f32 / 255.0).min(a),
                    a,
                ];
            }
        }
        return out;
    }

    // Pass 1: Horizontal (`bw x bh` -> `dw x bh`).
    let scale_x = (bw as f32) / (dw as f32);
    let filter_x = scale_x.max(1.0);
    let radius_x = 3.0 * filter_x;
    let mut horiz = vec![[0.0f32; 4]; dw * bh];

    let x_taps: Vec<(i32, i32, f32)> = (0..dw)
        .map(|dx| {
            let center = (dx as f32 + 0.5) * scale_x - 0.5;
            let i0 = (center - radius_x).floor() as i32;
            let i1 = (center + radius_x).ceil() as i32;
            (i0, i1, center)
        })
        .collect();

    let max_bx = (bw as i32) - 1;
    for y in 0..bh {
        let src_row = ((bbox.min_y as usize + y) * sw) * 4;
        let dst_row = y * dw;
        for (dx, &(i0, i1, center)) in x_taps.iter().enumerate() {
            let mut acc = [0.0f32; 4];
            let mut w_sum = 0.0f32;
            for ix in i0..=i1 {
                let w = lanczos3_weight((center - ix as f32) / filter_x);
                if w == 0.0 {
                    continue;
                }
                let cx = ix.clamp(0, max_bx) as usize;
                let si = src_row + (bbox.min_x as usize + cx) * 4;
                acc[0] += (pixels[si] as f32 / 255.0) * w;
                acc[1] += (pixels[si + 1] as f32 / 255.0) * w;
                acc[2] += (pixels[si + 2] as f32 / 255.0) * w;
                acc[3] += (pixels[si + 3] as f32 / 255.0) * w;
                w_sum += w;
            }
            if w_sum.abs() > 1e-6 {
                let inv = 1.0 / w_sum;
                horiz[dst_row + dx] = [acc[0] * inv, acc[1] * inv, acc[2] * inv, acc[3] * inv];
            }
        }
    }

    // Pass 2: Vertical (`dw x bh` -> `dw x dh`).
    let scale_y = (bh as f32) / (dh as f32);
    let filter_y = scale_y.max(1.0);
    let radius_y = 3.0 * filter_y;
    let mut out = vec![[0.0f32; 4]; dw * dh];
    let max_by = (bh as i32) - 1;

    for dy in 0..dh {
        let center = (dy as f32 + 0.5) * scale_y - 0.5;
        let j0 = (center - radius_y).floor() as i32;
        let j1 = (center + radius_y).ceil() as i32;
        let mut weights: Vec<(usize, f32)> = Vec::with_capacity(((j1 - j0 + 1).max(0)) as usize);
        let mut w_sum = 0.0f32;
        for jy in j0..=j1 {
            let w = lanczos3_weight((center - jy as f32) / filter_y);
            if w == 0.0 {
                continue;
            }
            let cy = jy.clamp(0, max_by) as usize;
            weights.push((cy * dw, w));
            w_sum += w;
        }
        let inv = if w_sum.abs() > 1e-6 { 1.0 / w_sum } else { 0.0 };
        let dst_row = dy * dw;
        for dx in 0..dw {
            let mut acc = [0.0f32; 4];
            for &(src_row, w) in &weights {
                let p = horiz[src_row + dx];
                acc[0] += p[0] * w;
                acc[1] += p[1] * w;
                acc[2] += p[2] * w;
                acc[3] += p[3] * w;
            }
            let a = (acc[3] * inv).clamp(0.0, 1.0);
            out[dst_row + dx] = [
                (acc[0] * inv).clamp(0.0, a),
                (acc[1] * inv).clamp(0.0, a),
                (acc[2] * inv).clamp(0.0, a),
                a,
            ];
        }
    }

    out
}

/// Fast O(W*H) 2-pass separable box blur over a single-channel `f32` alpha buffer, approximating
/// a smooth Gaussian shadow kernel for Branch-B inner glyph drop shadows.
fn blur_alpha_box_2pass(alpha: &mut [f32], side: usize, radius: usize) {
    if side == 0 || radius == 0 || alpha.len() != side * side {
        return;
    }
    let mut tmp = vec![0.0f32; side * side];
    let diam = (radius * 2 + 1) as f32;
    let r = radius as i32;
    let s = side as i32;

    for _ in 0..2 {
        // Horizontal pass: alpha -> tmp
        for y in 0..side {
            let row = y * side;
            let mut sum = 0.0f32;
            for k in -r..=r {
                let x = k.clamp(0, s - 1) as usize;
                sum += alpha[row + x];
            }
            for x in 0..side {
                tmp[row + x] = sum / diam;
                let remove_x = (x as i32 - r).clamp(0, s - 1) as usize;
                let add_x = (x as i32 + r + 1).clamp(0, s - 1) as usize;
                sum += alpha[row + add_x] - alpha[row + remove_x];
            }
        }
        // Vertical pass: tmp -> alpha
        for x in 0..side {
            let mut sum = 0.0f32;
            for k in -r..=r {
                let y = k.clamp(0, s - 1) as usize;
                sum += tmp[y * side + x];
            }
            for y in 0..side {
                alpha[y * side + x] = sum / diam;
                let remove_y = (y as i32 - r).clamp(0, s - 1) as usize;
                let add_y = (y as i32 + r + 1).clamp(0, s - 1) as usize;
                sum += tmp[add_y * side + x] - tmp[remove_y * side + x];
            }
        }
    }
}

/// Computes the tight bounding box of pixels whose alpha strictly exceeds `threshold`.
fn find_opaque_bbox(width: u32, height: u32, pixels: &[u8], threshold: u8) -> Option<PixelBBox> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(pixels.len()) {
        return None;
    }
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    let w_usize = width as usize;
    for y in 0..height {
        let row_base = (y as usize) * w_usize * 4;
        for x in 0..width {
            if pixels[row_base + (x as usize) * 4 + 3] > threshold {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    found.then_some(PixelBBox {
        min_x,
        min_y,
        max_x,
        max_y,
    })
}

/// Normalizes an extracted premultiplied RGBA8 application icon onto a canonical `256x256` square
/// canvas, defeating Windows `SHIL_JUMBO` 32px corner-stamp artifacts while keeping modern
/// high-resolution icons razor-sharp and free of redundant white borders:
///
/// 1. Scans `alpha > 16` to compute the tight non-transparent bounding box `opaque_bbox`.
/// 2. **Branch B (Legacy `<= 64px` / `SHIL_JUMBO` stamp rescue):** Strictly crops to `opaque_bbox`
///    (discarding up to 200px of empty canvas), upscales via 2-pass separable Lanczos3 to `66%`
///    (`148px`, within `64%~68%`) of the `224x224` squircle plate preserving exact aspect ratio,
///    and composites it with a soft inner drop shadow onto a macOS pale silver-mist gradient
///    `n = 4.0` superellipse plate (`#F6F7FA -> #E5E8F0`) centered inside `256x256`.
/// 3. **Branch A (`>= 96px`) & Medium (`65..=95px`):** Crops excessive empty transparent margins,
///    aspect-preservingly scales to fit the centered `224x224` `n = 4.0` superellipse safe zone
///    inside `256x256` (exact 1:1 copy when already `224px` tall/wide, band-limited Lanczos3
///    otherwise), and applies 4x4 supersampled superellipse corner clipping without adding any
///    redundant white border.
pub fn normalize_icon_to_square(width: u32, height: u32, pixels: Vec<u8>) -> IconRgba {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(pixels.len()) {
        return IconRgba {
            width,
            height,
            pixels,
        };
    }

    let Some(bbox) = find_opaque_bbox(width, height, &pixels, NORMALIZE_OPAQUE_ALPHA_THRESHOLD)
        .or_else(|| find_opaque_bbox(width, height, &pixels, 0))
    else {
        return pad_rgba_to_square(width, height, pixels);
    };

    let bw = bbox.max_x - bbox.min_x + 1;
    let bh = bbox.max_y - bbox.min_y + 1;
    let content_max = bw.max(bh);

    let out_size = NORMALIZE_CANVAS_PX;
    let out_usize = out_size as usize;
    let cx = out_size as f32 * 0.5;
    let cy = out_size as f32 * 0.5;
    let radius = NORMALIZE_SQUIRCLE_BOX_PX as f32 * 0.5; // 112.0 -> 224x224 centered in 256x256
    let tile_diam = radius * 2.0;
    let tile_top = cy - radius;

    // Branch B: Legacy small icon or SHIL_JUMBO 16/32/48/64px stamp rescue.
    if content_max <= 64 {
        let max_glyph = NORMALIZE_SMALL_GLYPH_MAX_PX as f32; // 148.0 (~66.07% of 224px plate)
        let (glyph_w, glyph_h) = if bw >= bh {
            let h = ((bh as f32 * max_glyph) / bw as f32)
                .round()
                .clamp(1.0, max_glyph) as u32;
            (NORMALIZE_SMALL_GLYPH_MAX_PX, h)
        } else {
            let w = ((bw as f32 * max_glyph) / bh as f32)
                .round()
                .clamp(1.0, max_glyph) as u32;
            (w, NORMALIZE_SMALL_GLYPH_MAX_PX)
        };

        let glyph = resample_bbox_premul_lanczos3(&pixels, width, bbox, glyph_w, glyph_h);
        let glyph_left = ((out_size - glyph_w) / 2) as usize;
        let glyph_top = ((out_size - glyph_h) / 2) as usize;
        let gw_usize = glyph_w as usize;
        let gh_usize = glyph_h as usize;

        // Soft inner drop shadow of the upscaled glyph cast onto the silver-mist squircle plate.
        let mut shadow_mask = vec![0.0f32; out_usize * out_usize];
        let shadow_dy = 4usize;
        for gy in 0..gh_usize {
            let sy = glyph_top + gy + shadow_dy;
            if sy >= out_usize {
                continue;
            }
            let src_row = gy * gw_usize;
            let dst_row = sy * out_usize + glyph_left;
            for gx in 0..gw_usize {
                shadow_mask[dst_row + gx] = glyph[src_row + gx][3];
            }
        }
        blur_alpha_box_2pass(&mut shadow_mask, out_usize, 5);

        // macOS pale silver-mist vertical gradient (`#F6F7FA -> #E5E8F0`).
        const PLATE_TOP: [f32; 3] = [246.0 / 255.0, 247.0 / 255.0, 250.0 / 255.0];
        const PLATE_BOT: [f32; 3] = [229.0 / 255.0, 232.0 / 255.0, 240.0 / 255.0];
        const SHADOW_RGB: [f32; 3] = [16.0 / 255.0, 24.0 / 255.0, 40.0 / 255.0];

        let mut out = vec![0u8; out_usize * out_usize * 4];
        for y in 0..out_usize {
            let py = y as f32 + 0.5;
            let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
            let bg_r = PLATE_TOP[0] + (PLATE_BOT[0] - PLATE_TOP[0]) * v_norm;
            let bg_g = PLATE_TOP[1] + (PLATE_BOT[1] - PLATE_TOP[1]) * v_norm;
            let bg_b = PLATE_TOP[2] + (PLATE_BOT[2] - PLATE_TOP[2]) * v_norm;
            let row_out = y * out_usize * 4;

            for x in 0..out_usize {
                let px = x as f32 + 0.5;
                let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
                let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);
                if cov <= 0.0 {
                    continue;
                }

                // Soft inner glyph drop shadow strictly inside the plate.
                let sh_a = (shadow_mask[y * out_usize + x] * 0.18).clamp(0.0, 0.35);
                let inv_sh = 1.0 - sh_a;
                let mut r = bg_r * inv_sh + SHADOW_RGB[0] * sh_a;
                let mut g = bg_g * inv_sh + SHADOW_RGB[1] * sh_a;
                let mut b = bg_b * inv_sh + SHADOW_RGB[2] * sh_a;

                // SrcOver premultiplied upscaled glyph over plate + shadow.
                if x >= glyph_left
                    && x < glyph_left + gw_usize
                    && y >= glyph_top
                    && y < glyph_top + gh_usize
                {
                    let gp = glyph[(y - glyph_top) * gw_usize + (x - glyph_left)];
                    let inv_ga = 1.0 - gp[3];
                    r = gp[0] + r * inv_ga;
                    g = gp[1] + g * inv_ga;
                    b = gp[2] + b * inv_ga;
                }

                let mut rgb_pm = [r * cov, g * cov, b * cov];
                let mut tile_a = cov;

                // Subtle 1.2px top-lit inner specular rim on the silver-mist plate.
                if sd <= 0.5 && sd > -1.2 {
                    let raw_band = (1.0 - (sd.min(0.0).abs() / 1.2)).clamp(0.0, 1.0);
                    let rim_band = raw_band * raw_band * (3.0 - 2.0 * raw_band);
                    let rim_strength = if v_norm < 0.35 {
                        0.26 - (v_norm / 0.35) * 0.18
                    } else {
                        0.08 - ((v_norm - 0.35) / 0.65) * 0.04
                    };
                    let rim_a = (rim_band * rim_strength * tile_a).clamp(0.0, 1.0);
                    let inv_rim = 1.0 - rim_a;
                    rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
                    rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
                    rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
                    tile_a = (rim_a + tile_a * inv_rim).min(1.0);
                }

                let a_u8 = (tile_a * 255.0).round().clamp(0.0, 255.0) as u8;
                let max_rgb = a_u8 as f32;
                let idx = row_out + x * 4;
                out[idx] = (rgb_pm[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
                out[idx + 1] = (rgb_pm[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
                out[idx + 2] = (rgb_pm[2] * 255.0).round().clamp(0.0, max_rgb) as u8;
                out[idx + 3] = a_u8;
            }
        }

        return IconRgba {
            width: out_size,
            height: out_size,
            pixels: out,
        };
    }

    // Branch A (`content_max >= 96`) and Medium (`65..=95`):
    // Crop oversized empty transparent frames, scale smoothly to fit the centered `224x224`
    // superellipse safe zone inside `256x256` preserving aspect ratio, and apply `n = 4.0`
    // continuous squircle clipping directly without adding any extra white border.
    let target_box = NORMALIZE_SQUIRCLE_BOX_PX as f32;
    let (dst_w, dst_h) = if bw >= bh {
        let h = ((bh as f32 * target_box) / bw as f32)
            .round()
            .clamp(1.0, target_box) as u32;
        (NORMALIZE_SQUIRCLE_BOX_PX, h)
    } else {
        let w = ((bw as f32 * target_box) / bh as f32)
            .round()
            .clamp(1.0, target_box) as u32;
        (w, NORMALIZE_SQUIRCLE_BOX_PX)
    };

    // Detect whether the source already has transparent rounded/squircle/circular corners inside
    // its tight bounding box so we avoid double-multiplying anti-aliased edge coverage.
    let src_alpha_at = |x: u32, y: u32| -> u8 {
        pixels[((y as usize) * (width as usize) + (x as usize)) * 4 + 3]
    };
    let corners_already_transparent = src_alpha_at(bbox.min_x, bbox.min_y) <= 16
        && src_alpha_at(bbox.max_x, bbox.min_y) <= 16
        && src_alpha_at(bbox.min_x, bbox.max_y) <= 16
        && src_alpha_at(bbox.max_x, bbox.max_y) <= 16;

    // Pre-halve oversized images (`> 512px`) via exact 2x2 box averaging so Lanczos3 stays fast.
    let resampled = if width > 512 || height > 512 {
        let mut cur = IconRgba {
            width,
            height,
            pixels,
        };
        while cur.width > 512 || cur.height > 512 {
            cur = downscale_2x2_box_rgba(cur.width, cur.height, &cur.pixels);
        }
        let reduced_bbox = find_opaque_bbox(
            cur.width,
            cur.height,
            &cur.pixels,
            NORMALIZE_OPAQUE_ALPHA_THRESHOLD,
        )
        .or_else(|| find_opaque_bbox(cur.width, cur.height, &cur.pixels, 0))
        .unwrap_or(PixelBBox {
            min_x: 0,
            min_y: 0,
            max_x: cur.width - 1,
            max_y: cur.height - 1,
        });
        resample_bbox_premul_lanczos3(&cur.pixels, cur.width, reduced_bbox, dst_w, dst_h)
    } else {
        resample_bbox_premul_lanczos3(&pixels, width, bbox, dst_w, dst_h)
    };

    let dst_left = ((out_size - dst_w) / 2) as usize;
    let dst_top = ((out_size - dst_h) / 2) as usize;
    let dw_usize = dst_w as usize;
    let dh_usize = dst_h as usize;

    let mut out = vec![0u8; out_usize * out_usize * 4];
    for dy in 0..dh_usize {
        let y = dst_top + dy;
        let py = y as f32 + 0.5;
        let row_out = y * out_usize * 4;
        let src_row = dy * dw_usize;
        for dx in 0..dw_usize {
            let x = dst_left + dx;
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
            let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);
            if cov <= 0.0 {
                continue;
            }
            let sample = resampled[src_row + dx];
            if sample[3] <= 0.0 {
                continue;
            }
            let (r, g, b, a) = if cov >= 1.0 {
                (sample[0], sample[1], sample[2], sample[3])
            } else if corners_already_transparent {
                if sample[3] > cov {
                    let s = cov / sample[3];
                    (sample[0] * s, sample[1] * s, sample[2] * s, cov)
                } else {
                    (sample[0], sample[1], sample[2], sample[3])
                }
            } else {
                (
                    sample[0] * cov,
                    sample[1] * cov,
                    sample[2] * cov,
                    sample[3] * cov,
                )
            };

            let a_u8 = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let idx = row_out + x * 4;
            out[idx] = (r * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 1] = (g * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 2] = (b * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: out_size,
        height: out_size,
        pixels: out,
    }
}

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
pub(crate) fn hicon_to_rgba_dual_bg(hicon: HICON, target_px: u32) -> Result<IconRgba> {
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

fn read_hbitmap_bgra(hdc: HDC, hbitmap: HBITMAP) -> Result<(u32, u32, Vec<u8>)> {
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

/// Normalizes a filesystem path for Win32 Shell parsing APIs (`SHCreateItemFromParsingName`,
/// `SHGetFileInfoW`), collapsing redundant interior path separators (e.g. `C:\Dir\\icon.ico` ->
/// `C:\Dir\icon.ico`, which installers frequently write into `.lnk` `IconLocation` and which
/// `SHCreateItemFromParsingName` otherwise rejects with `E_INVALIDARG / 0x80070057`) while
/// preserving `shell:` URIs, extended `\\?\` prefixes, and UNC `\\server\share` prefixes.
pub fn normalize_shell_parsing_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.to_ascii_lowercase().starts_with("shell:") {
        return trimmed.to_string();
    }
    let bs = trimmed.replace('/', "\\");
    let (prefix, rest) = if let Some(r) = bs.strip_prefix(r"\\?\") {
        (r"\\?\", r)
    } else if let Some(r) = bs.strip_prefix(r"\\") {
        (r"\\", r)
    } else {
        ("", bs.as_str())
    };
    let mut out = String::with_capacity(bs.len());
    out.push_str(prefix);
    let mut prev_sep = false;
    for ch in rest.chars() {
        if ch == '\\' {
            if !prev_sep {
                out.push('\\');
                prev_sep = true;
            }
        } else {
            out.push(ch);
            prev_sep = false;
        }
    }
    out
}

/// Expands Windows `%ENV_VAR%` placeholders (e.g. `%SystemRoot%`, `%LOCALAPPDATA%`,
/// `%ProgramFiles%`) using Win32 `ExpandEnvironmentStringsW`.
pub fn expand_env_strings(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.contains('%') {
        return trimmed.to_string();
    }
    let wide = HSTRING::from(trimmed);
    let needed = unsafe { ExpandEnvironmentStringsW(&wide, None) };
    if needed == 0 || needed > 32_768 {
        return trimmed.to_string();
    }
    let mut buf = vec![0u16; needed as usize];
    let written = unsafe { ExpandEnvironmentStringsW(&wide, Some(&mut buf)) };
    if written == 0 || written > needed {
        return trimmed.to_string();
    }
    utf16_slice_to_string(&buf[..(written as usize).min(buf.len())])
        .trim()
        .to_string()
}

/// Decodes a text file (`.url`) tolerating UTF-8 (with or without BOM), UTF-16 LE BOM,
/// and UTF-16 BE BOM.
pub(crate) fn read_text_file_lossy(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
            .collect();
        return Some(String::from_utf16_lossy(&u16s));
    }
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[hi, lo]| u16::from_be_bytes([hi, lo]))
            .collect();
        return Some(String::from_utf16_lossy(&u16s));
    }
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    Some(String::from_utf8_lossy(slice).into_owned())
}

/// Parsed metadata from a Windows `.url` `[InternetShortcut]` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UrlShortcutFields {
    pub url: Option<String>,
    pub icon_file: Option<PathBuf>,
    pub icon_index: i32,
}

/// Parses `URL=`, `IconFile=`, and `IconIndex=` from a Windows `.url` file, expanding any
/// `%ENV%` references via `ExpandEnvironmentStringsW` and normalizing interior separators.
pub fn parse_url_shortcut_fields(url_path: &Path) -> UrlShortcutFields {
    let Some(content) = read_text_file_lossy(url_path) else {
        return UrlShortcutFields::default();
    };
    let mut fields = UrlShortcutFields::default();
    for line in content.lines() {
        let trimmed = line.trim();
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        let key_trim = key.trim();
        let val_trim = val.trim().trim_matches('"').trim();
        if key_trim.eq_ignore_ascii_case("URL") {
            if !val_trim.is_empty() && fields.url.is_none() {
                fields.url = Some(val_trim.to_string());
            }
        } else if key_trim.eq_ignore_ascii_case("IconFile") {
            if !val_trim.is_empty() && fields.icon_file.is_none() {
                let expanded = expand_env_strings(val_trim);
                let norm = normalize_shell_parsing_path(Path::new(&expanded));
                if !norm.is_empty() {
                    fields.icon_file = Some(PathBuf::from(norm));
                }
            }
        } else if key_trim.eq_ignore_ascii_case("IconIndex")
            && let Ok(idx) = val_trim.parse::<i32>()
        {
            fields.icon_index = idx;
        }
    }
    fields
}

/// Parses `(icon_file_path, icon_index)` from a `.url` shortcut after environment expansion.
pub fn parse_url_icon_location(url_path: &Path) -> Option<(PathBuf, i32)> {
    let fields = parse_url_shortcut_fields(url_path);
    fields.icon_file.map(|p| (p, fields.icon_index))
}

const ICO_PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Decodes a single WIC stream picking the highest-resolution frame across all frames
/// (`0..decoder.GetFrameCount()`), preventing multi-frame `.ico` files from falling back to a
/// tiny `16x16` frame 0.
fn decode_best_frame_wic(bytes: &[u8]) -> Result<IconRgba> {
    if bytes.is_empty() {
        return Err(ShellWin32Error::InvalidState("empty image buffer".into()));
    }
    let _com = ComGuard::init_sta();
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| ShellWin32Error::win32("CoCreateInstance(CLSID_WICImagingFactory)", e))?;

    let stream: IWICStream = unsafe { factory.CreateStream() }
        .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateStream", e))?;
    unsafe { stream.InitializeFromMemory(bytes) }
        .map_err(|e| ShellWin32Error::win32("IWICStream::InitializeFromMemory", e))?;

    let decoder = unsafe {
        factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )
    }
    .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateDecoderFromStream", e))?;

    let frame_count = unsafe { decoder.GetFrameCount() }.unwrap_or(1).max(1);
    let mut best_frame = None;
    let mut best_score: (u32, u64) = (0, 0);
    let mut best_dims: (u32, u32) = (0, 0);

    for idx in 0..frame_count {
        let Ok(frame) = (unsafe { decoder.GetFrame(idx) }) else {
            continue;
        };
        let mut w: u32 = 0;
        let mut h: u32 = 0;
        if unsafe { frame.GetSize(&mut w, &mut h) }.is_err() {
            continue;
        }
        if w == 0 || h == 0 || w > 2048 || h > 2048 {
            continue;
        }
        let max_dim = w.max(h);
        let area = u64::from(w) * u64::from(h);
        let score = (max_dim, area);
        if score > best_score {
            best_score = score;
            best_dims = (w, h);
            best_frame = Some(frame);
        }
    }

    let frame = best_frame.ok_or_else(|| {
        ShellWin32Error::InvalidState("WIC decoder contained no valid image frames".into())
    })?;
    let (width, height) = best_dims;

    let converter = unsafe { factory.CreateFormatConverter() }
        .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateFormatConverter", e))?;
    unsafe {
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None::<&IWICPalette>,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|e| ShellWin32Error::win32("IWICFormatConverter::Initialize(32bppBGRA)", e))?;

    let stride = width * 4;
    let mut bgra = vec![0u8; (stride * height) as usize];
    unsafe { converter.CopyPixels(std::ptr::null(), stride, &mut bgra) }
        .map_err(|e| ShellWin32Error::win32("IWICFormatConverter::CopyPixels", e))?;

    let pixels = bgra_to_premultiplied_rgba(&bgra, None);
    Ok(IconRgba {
        width,
        height,
        pixels,
    })
}

/// Decodes `.ico` or image bytes, prioritizing the highest-resolution frame (explicitly preferring
/// `256x256` PNG-compressed frames inside multi-resolution `.ico` containers).
pub fn decode_largest_ico_or_image_bytes(bytes: &[u8]) -> Result<IconRgba> {
    // Fast-path ICO directory header inspection: extract largest embedded PNG frame directly
    // (guaranteed 256x256 PNG frame priority with exact native dimensions).
    if bytes.len() >= 22 {
        let reserved = u16::from_le_bytes([bytes[0], bytes[1]]);
        let icon_type = u16::from_le_bytes([bytes[2], bytes[3]]);
        let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
        if reserved == 0
            && (icon_type == 1 || icon_type == 2)
            && count > 0
            && count <= 256
            && bytes.len() >= 6 + count * 16
        {
            type PngIcoCandidate<'a> = ((u32, u16, u32), &'a [u8]);
            let mut best_png: Option<PngIcoCandidate<'_>> = None;
            let mut max_any_dim = 0u32;

            for i in 0..count {
                let off = 6 + i * 16;
                let w = if bytes[off] == 0 { 256u32 } else { u32::from(bytes[off]) };
                let h = if bytes[off + 1] == 0 { 256u32 } else { u32::from(bytes[off + 1]) };
                let bpp = u16::from_le_bytes([bytes[off + 6], bytes[off + 7]]);
                let res_len = u32::from_le_bytes([
                    bytes[off + 8],
                    bytes[off + 9],
                    bytes[off + 10],
                    bytes[off + 11],
                ]) as usize;
                let res_off = u32::from_le_bytes([
                    bytes[off + 12],
                    bytes[off + 13],
                    bytes[off + 14],
                    bytes[off + 15],
                ]) as usize;
                let Some(end) = res_off.checked_add(res_len) else {
                    continue;
                };
                if end > bytes.len() || res_len < 8 {
                    continue;
                }
                let dim = w.max(h);
                max_any_dim = max_any_dim.max(dim);
                let payload = &bytes[res_off..end];
                if payload.starts_with(ICO_PNG_SIGNATURE) {
                    let key = (dim, bpp, res_len as u32);
                    if best_png.as_ref().is_none_or(|(best_k, _)| key > *best_k) {
                        best_png = Some((key, payload));
                    }
                }
            }

            if let Some(((png_dim, _, _), png_slice)) = best_png
                && png_dim >= max_any_dim
                && let Ok(decoded) = decode_best_frame_wic(png_slice)
            {
                return Ok(decoded);
            }
        }
    }

    decode_best_frame_wic(bytes)
}

#[inline]
fn raw_icon_opaque_max_dim(icon: &IconRgba) -> u32 {
    find_opaque_bbox(
        icon.width,
        icon.height,
        &icon.pixels,
        NORMALIZE_OPAQUE_ALPHA_THRESHOLD,
    )
    .or_else(|| find_opaque_bbox(icon.width, icon.height, &icon.pixels, 0))
    .map_or(0, |b| (b.max_x - b.min_x + 1).max(b.max_y - b.min_y + 1))
}

#[inline]
pub(crate) fn icon_has_visible_pixels(icon: &IconRgba) -> bool {
    raw_icon_opaque_max_dim(icon) > 0
}

fn decode_direct_image_raw(path: &Path) -> Option<IconRgba> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "ico" | "png" | "jpg" | "jpeg" | "bmp" | "webp") {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let decoded = decode_largest_ico_or_image_bytes(&bytes).ok()?;
    icon_has_visible_pixels(&decoded).then_some(decoded)
}

fn try_decode_direct_image_icon(path: &Path, target_px: u32) -> Option<IconRgba> {
    let decoded = decode_direct_image_raw(path)?;
    let squared = normalize_icon_to_square(decoded.width, decoded.height, decoded.pixels);
    Some(downscale_icon_rgba_fast(squared, target_px.max(16)))
}

/// Extracts a raw `HICON` from a PE binary (`.exe`/`.dll`/`.cpl`/`.icl`/`.ico`) at native
/// `256x256` via `PrivateExtractIconsW`, supporting both positive 0-based indices and negative
/// Win32 resource IDs without `SHIL_JUMBO` transparent-margin pollution.
fn extract_pe_icon_raw(path: &Path, icon_index: i32, extract_px: u32) -> Option<IconRgba> {
    let norm = normalize_shell_parsing_path(path);
    if norm.is_empty() || norm.to_ascii_lowercase().starts_with("shell:") {
        return None;
    }
    let wide = HSTRING::from(norm.as_str());
    let wide_slice: &[u16] = &wide;
    if wide_slice.len() >= 260 {
        return None;
    }
    let mut fixed = [0u16; 260];
    fixed[..wide_slice.len()].copy_from_slice(wide_slice);

    let side = extract_px.clamp(16, 256) as i32;
    let mut icons = [HICON::default(); 1];
    let mut icon_id: u32 = 0;
    let extracted = unsafe {
        PrivateExtractIconsW(
            &fixed,
            icon_index,
            side,
            side,
            Some(&mut icons),
            Some(&mut icon_id),
            0,
        )
    };
    if extracted == 0 || extracted == u32::MAX || icons[0].0.is_null() {
        return None;
    }
    let _guard = OwnedHIcon(icons[0]);
    let raw = hicon_to_rgba(icons[0]).ok()?;
    icon_has_visible_pixels(&raw).then_some(raw)
}

/// Extracts a raw icon from an icon source `(path, icon_index)`:
/// - `.ico` / image files -> largest frame (preferring `256x256` PNG frame)
/// - `.exe` / `.dll` / PE resource files -> `PrivateExtractIconsW(..., 256, 256, ...)`
fn extract_icon_source_raw(path: &Path, icon_index: i32, extract_px: u32) -> Option<IconRgba> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if matches!(ext.as_str(), "ico" | "png" | "jpg" | "jpeg" | "bmp" | "webp") {
        if icon_index == 0
            && let Some(img) = decode_direct_image_raw(path)
        {
            return Some(img);
        }
        if ext == "ico"
            && let Some(pe) = extract_pe_icon_raw(path, icon_index, extract_px)
        {
            return Some(pe);
        }
        return None;
    }

    if matches!(
        ext.as_str(),
        "exe" | "dll" | "icl" | "ocx" | "cpl" | "mun" | "scr"
    ) {
        return extract_pe_icon_raw(path, icon_index, extract_px);
    }

    None
}

fn parse_squirrel_app_version_key(dir_name: &str) -> Option<(Vec<u64>, String)> {
    let lower = dir_name.to_ascii_lowercase();
    let suffix = lower.strip_prefix("app-")?;
    if suffix.is_empty() {
        return None;
    }
    let nums: Vec<u64> = suffix
        .split(['.', '-', '_'])
        .filter_map(|seg| seg.parse::<u64>().ok())
        .collect();
    Some((nums, lower))
}

/// Resolves real icon source candidates behind a Squirrel / Electron `Update.exe` launcher stub
/// (e.g. `Update.exe --processStart Discord.exe`):
/// 1. Newest versioned sibling `app-*\<App.exe>` sorted by semantic version descending
///    (`app-1.10.0` before `app-1.2.9`),
/// 2. Sibling root `app.ico`,
/// 3. Fallback `<newest app-*>\app.ico`.
pub fn resolve_squirrel_wrapper_targets(update_exe: &Path, args: &str) -> Vec<PathBuf> {
    let is_update_exe = update_exe
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("update.exe"));
    if !is_update_exe {
        return Vec::new();
    }
    let Some(app_exe_lower) = crate::window_tracker::extract_squirrel_process_start_arg(args)
    else {
        return Vec::new();
    };
    let Some(base_dir) = update_exe.parent() else {
        return Vec::new();
    };

    let app_exe_with_ext = if app_exe_lower.ends_with(".exe") {
        app_exe_lower.clone()
    } else {
        format!("{app_exe_lower}.exe")
    };

    let mut versioned_dirs: Vec<((Vec<u64>, String), PathBuf)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(base_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Some(vkey) = parse_squirrel_app_version_key(name) {
                versioned_dirs.push((vkey, p));
            }
        }
    }
    // Descending semantic version order (newest `app-*` first).
    versioned_dirs.sort_by(|(a, _), (b, _)| b.cmp(a));

    let mut candidates = Vec::new();
    for (_, dir) in &versioned_dirs {
        let mut matched_exact_case = false;
        if let Ok(sub_rd) = std::fs::read_dir(dir) {
            for sub in sub_rd.flatten() {
                let sp = sub.path();
                if sp.is_file()
                    && sp
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| {
                            n.eq_ignore_ascii_case(&app_exe_lower)
                                || n.eq_ignore_ascii_case(&app_exe_with_ext)
                        })
                {
                    candidates.push(sp);
                    matched_exact_case = true;
                    break;
                }
            }
        }
        if !matched_exact_case {
            let direct = dir.join(&app_exe_with_ext);
            if direct.is_file() {
                candidates.push(direct);
            }
        }
    }

    let root_ico = base_dir.join("app.ico");
    if root_ico.is_file() {
        candidates.push(root_ico);
    }

    for (_, dir) in &versioned_dirs {
        let sub_ico = dir.join("app.ico");
        if sub_ico.is_file() {
            candidates.push(sub_ico);
        }
    }

    candidates
}

struct LnkIconMeta {
    target_path: Option<PathBuf>,
    arguments: String,
    icon_location: Option<(PathBuf, i32)>,
    aumid: Option<String>,
}

fn read_lnk_icon_meta(lnk_path: &Path) -> Option<LnkIconMeta> {
    let link: IShellLinkW =
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let persist: IPersistFile = link.cast().ok()?;
    let wide = HSTRING::from(normalize_shell_parsing_path(lnk_path));
    unsafe { persist.Load(&wide, STGM_READ) }.ok()?;

    let mut target_buf = [0u16; 1024];
    let target_path = if unsafe { link.GetPath(&mut target_buf, std::ptr::null_mut(), 0) }.is_ok() {
        let raw = utf16_slice_to_string(&target_buf);
        let expanded = expand_env_strings(&raw);
        let norm = normalize_shell_parsing_path(Path::new(&expanded));
        (!norm.is_empty()).then(|| PathBuf::from(norm))
    } else {
        None
    };

    let mut args_buf = [0u16; 1024];
    let arguments = if unsafe { link.GetArguments(&mut args_buf) }.is_ok() {
        utf16_slice_to_string(&args_buf).trim().to_string()
    } else {
        String::new()
    };

    let mut icon_buf = [0u16; 1024];
    let mut icon_index: i32 = 0;
    let icon_location = if unsafe { link.GetIconLocation(&mut icon_buf, &mut icon_index) }.is_ok() {
        let raw = utf16_slice_to_string(&icon_buf);
        let expanded = expand_env_strings(&raw);
        let norm = normalize_shell_parsing_path(Path::new(&expanded));
        (!norm.is_empty()).then(|| (PathBuf::from(norm), icon_index))
    } else {
        None
    };

    let aumid = link.cast::<IPropertyStore>().ok().and_then(|store| {
        let prop = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_ID) }.ok()?;
        let s = prop.to_string();
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    });

    Some(LnkIconMeta {
        target_path,
        arguments,
        icon_location,
        aumid,
    })
}

fn paths_match_ascii_ci(a: &Path, b: &Path) -> bool {
    normalize_shell_parsing_path(a).eq_ignore_ascii_case(&normalize_shell_parsing_path(b))
}

/// Tier 1: Dedicated `.url` icon extractor (`IconFile=` + `IconIndex=` with
/// `ExpandEnvironmentStringsW`, largest-frame `.ico` / 256px PNG priority, or
/// `PrivateExtractIconsW(..., 256, 256, ...)` for `.exe`/`.dll`).
fn extract_url_icon_raw(url_path: &Path) -> Option<IconRgba> {
    let (icon_file, icon_index) = parse_url_icon_location(url_path)?;
    if !icon_file.exists() {
        return None;
    }
    extract_icon_source_raw(&icon_file, icon_index, DEFAULT_ICON_SIZE)
}

/// Tier 2 + Tier 3 for `.lnk` shortcuts:
/// 1. Explicit `IShellLinkW::GetIconLocation` (expanded via `ExpandEnvironmentStringsW`,
///    supporting positive indices and negative resource IDs) via largest-frame `.ico` or
///    `PrivateExtractIconsW(..., 256, 256, ...)`.
/// 2. Squirrel/Electron `Update.exe --processStart <App.exe>` wrapper penetration when the `.lnk`
///    did not yield a `>= 64px` icon (or pointed to `Update.exe` itself / a stale version path),
///    resolving newest `app-*\<App.exe>` or sibling `app.ico`.
/// 3. Native target `.exe` `PrivateExtractIconsW(exe, 0, 256, 256, ...)` (plus UWP/AppExecLink
///    unplated asset extraction).
fn extract_lnk_icon_raw(lnk_path: &Path, target_px: u32) -> Option<IconRgba> {
    let meta = read_lnk_icon_meta(lnk_path)?;
    let squirrel_targets = meta
        .target_path
        .as_deref()
        .map(|tp| resolve_squirrel_wrapper_targets(tp, &meta.arguments))
        .unwrap_or_default();
    let is_squirrel_wrapper = !squirrel_targets.is_empty();

    let mut small_fallback: Option<IconRgba> = None;

    // 2a. Explicit custom IconLocation (skipping direct pointer to Squirrel Update.exe itself).
    if let Some((ref icon_path, icon_index)) = meta.icon_location {
        let points_to_update_stub = is_squirrel_wrapper
            && meta
                .target_path
                .as_deref()
                .is_some_and(|tp| paths_match_ascii_ci(icon_path, tp));
        if !points_to_update_stub
            && icon_path.exists()
            && let Some(raw) = extract_icon_source_raw(icon_path, icon_index, DEFAULT_ICON_SIZE)
        {
            if !is_squirrel_wrapper || raw_icon_opaque_max_dim(&raw) >= 64 {
                return Some(raw);
            }
            small_fallback = Some(raw);
        }
    }

    // 2b. Squirrel/Electron `Update.exe` wrapper penetration (`app-*\<App.exe>` / `app.ico`).
    if is_squirrel_wrapper {
        for cand in &squirrel_targets {
            if let Some(raw) = extract_icon_source_raw(cand, 0, DEFAULT_ICON_SIZE) {
                if raw_icon_opaque_max_dim(&raw) >= 64 {
                    return Some(raw);
                }
                if small_fallback.is_none() {
                    small_fallback = Some(raw);
                }
            }
        }
    }

    // 2c. UWP / AppExecLink unplated asset check.
    if let Some(ref tp) = meta.target_path
        && let Some(alias) = resolve_app_exec_alias(tp)
    {
        if !alias.aumid.is_empty()
            && let Some(uwp_raw) = extract_uwp_unplated_icon_raw(&alias.aumid)
        {
            return Some(uwp_raw);
        }
        if alias.exe_path.exists()
            && let Some(raw) = extract_pe_icon_raw(&alias.exe_path, 0, DEFAULT_ICON_SIZE)
        {
            return Some(raw);
        }
    }
    if meta.target_path.is_none()
        && let Some(ref aumid) = meta.aumid
        && aumid.contains('!')
        && let Some(uwp_raw) = extract_uwp_unplated_icon_raw(aumid)
    {
        return Some(uwp_raw);
    }

    let _ = target_px;

    // 3. Tier 3: Native PE extraction directly from target `.exe` (`PrivateExtractIconsW 256x256`).
    if let Some(ref tp) = meta.target_path
        && tp.exists()
        && let Some(raw) = extract_icon_source_raw(tp, 0, DEFAULT_ICON_SIZE)
    {
        return Some(raw);
    }

    small_fallback
}

fn try_extract_icon_via_shgetfileinfo_raw(normalized: &str) -> Option<IconRgba> {
    if normalized.is_empty() || normalized.to_ascii_lowercase().starts_with("shell:") {
        return None;
    }
    let wide = HSTRING::from(normalized);
    let mut sfi = SHFILEINFOW::default();
    let ok = unsafe {
        SHGetFileInfoW(
            &wide,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if ok == 0 || sfi.hIcon.0.is_null() {
        return None;
    }
    let _guard = OwnedHIcon(sfi.hIcon);
    let raw = hicon_to_rgba(sfi.hIcon).ok()?;
    icon_has_visible_pixels(&raw).then_some(raw)
}

fn extract_icon_from_shell_item_raw(normalized: &str, request_size: i32) -> Result<IconRgba> {
    let wide = HSTRING::from(normalized);

    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(&wide, None) }
            .map_err(|e| ShellWin32Error::win32("SHCreateItemFromParsingName", e))?;

    const E_PENDING_CODE: i32 = 0x8000_000Au32 as i32;
    let mut hbitmap = HBITMAP::default();
    for attempt in 0..4 {
        match unsafe {
            factory.GetImage(
                SIZE {
                    cx: request_size,
                    cy: request_size,
                },
                SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY,
            )
        } {
            Ok(bmp) => {
                hbitmap = bmp;
                break;
            }
            Err(e) if e.code().0 == E_PENDING_CODE && attempt < 3 => {
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                return Err(ShellWin32Error::win32("IShellItemImageFactory::GetImage", e));
            }
        }
    }

    if hbitmap.0.is_null() {
        return Err(ShellWin32Error::NotFound(format!(
            "IShellItemImageFactory returned null HBITMAP for {normalized}"
        )));
    }
    let _bmp_guard = OwnedHBitmap(hbitmap);
    let dc = OwnedScreenDc::acquire()?;
    let (width, height, bgra) = read_hbitmap_bgra(dc.0, hbitmap)?;
    let pixels = bgra_to_premultiplied_rgba(&bgra, None);
    Ok(IconRgba {
        width,
        height,
        pixels,
    })
}

fn finalize_app_icon(raw: IconRgba, target_px: u32) -> IconRgba {
    let normalized_sq = normalize_icon_to_square(raw.width, raw.height, raw.pixels);
    downscale_icon_rgba_fast(normalized_sq, target_px.max(16))
}

/// Primary 4-tier High-DPI icon extractor for `.url`, `.lnk`, `.exe`, `.ico`, `.appref-ms`,
/// folders, or `shell:` URIs:
///
/// 1. **Tier 1 (`.url`)**: Parses `IconFile=` / `IconIndex=` (with `ExpandEnvironmentStringsW`),
///    decoding the largest `.ico` frame (`256x256` PNG preferred) or `PrivateExtractIconsW(256)`.
/// 2. **Tier 2 (`.lnk`)**: Reads `IShellLinkW::GetIconLocation` (expanded env vars, positive &
///    negative resource IDs) via `PrivateExtractIconsW(256)` / largest `.ico`, and penetrates
///    Squirrel/Electron `Update.exe --processStart <App.exe>` wrappers to newest `app-*\<App.exe>`
///    or sibling `app.ico`.
/// 3. **Tier 3 (Native PE)**: Extracts directly from `.exe`/`.dll` via
///    `PrivateExtractIconsW(..., 0, 256, 256, ...)` without `SHIL_JUMBO` stamp margins.
/// 4. **Tier 4 (ShellItem Fallback)**: Falls back to
///    `IShellItemImageFactory::GetImage(256, 256, SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY)` (always
///    preserving `SIIGBF_ICONONLY`) and `SHGetFileInfoW`, normalizing once via
///    [`normalize_icon_to_square`].
pub fn extract_icon_from_path(path: &Path, size: u32) -> Result<IconRgba> {
    let _com = ComGuard::init_sta();
    let target_px = size.max(16);
    let raw_str = path.to_string_lossy();
    let expanded = if raw_str.contains('%') {
        expand_env_strings(&raw_str)
    } else {
        raw_str.into_owned()
    };
    let normalized = normalize_shell_parsing_path(Path::new(&expanded));
    let norm_path = Path::new(&normalized);
    let ext = norm_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    // Tier 1: `.url` shortcut dedicated extraction.
    if ext == "url"
        && let Some(raw) = extract_url_icon_raw(norm_path)
    {
        return Ok(finalize_app_icon(raw, target_px));
    }

    // Tier 2 + Tier 3: `.lnk` explicit IconLocation + Squirrel penetration + target PE extraction.
    if ext == "lnk"
        && let Some(raw) = extract_lnk_icon_raw(norm_path, target_px)
    {
        return Ok(finalize_app_icon(raw, target_px));
    }

    // Direct `.ico` / raster image file (largest frame / 256px PNG priority).
    if matches!(ext.as_str(), "ico" | "png" | "jpg" | "jpeg" | "bmp" | "webp")
        && let Some(icon) = try_decode_direct_image_icon(norm_path, target_px)
    {
        return Ok(icon);
    }

    // Tier 3: Native PE executable/library `PrivateExtractIconsW(..., 0, 256, 256, ...)`.
    if matches!(ext.as_str(), "exe" | "dll" | "cpl" | "scr" | "icl") {
        if let Some(alias) = resolve_app_exec_alias(norm_path) {
            if !alias.aumid.is_empty()
                && let Some(uwp) = extract_uwp_unplated_icon(&alias.aumid, target_px)
            {
                return Ok(uwp);
            }
            if alias.exe_path.exists()
                && let Some(raw) = extract_pe_icon_raw(&alias.exe_path, 0, DEFAULT_ICON_SIZE)
            {
                return Ok(finalize_app_icon(raw, target_px));
            }
        }
        if norm_path.exists()
            && let Some(raw) = extract_pe_icon_raw(norm_path, 0, DEFAULT_ICON_SIZE)
        {
            return Ok(finalize_app_icon(raw, target_px));
        }
    }

    // Tier 4: Fallback ShellItem (`IShellItemImageFactory::GetImage(256, 256, SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY)`).
    let request_size = DEFAULT_ICON_SIZE.max(target_px) as i32;
    match extract_icon_from_shell_item_raw(&normalized, request_size) {
        Ok(raw) if icon_has_visible_pixels(&raw) => Ok(finalize_app_icon(raw, target_px)),
        Ok(_) => {
            if let Some(sfi_raw) = try_extract_icon_via_shgetfileinfo_raw(&normalized) {
                return Ok(finalize_app_icon(sfi_raw, target_px));
            }
            Err(ShellWin32Error::NotFound(format!(
                "IShellItemImageFactory produced empty icon for {normalized}"
            )))
        }
        Err(primary_err) => {
            if let Some(wic_icon) = try_decode_direct_image_icon(norm_path, target_px) {
                return Ok(wic_icon);
            }
            if let Some(sfi_raw) = try_extract_icon_via_shgetfileinfo_raw(&normalized) {
                return Ok(finalize_app_icon(sfi_raw, target_px));
            }
            Err(primary_err)
        }
    }
}

const IO_REPARSE_TAG_APPEXECLINK: u32 = 0x8000_001B;
const FSCTL_GET_REPARSE_POINT_CODE: u32 = 0x0009_00A8;

/// Resolved metadata extracted from a Windows `AppExecLink` (`0x8000001B`) execution alias
/// (e.g. `%LOCALAPPDATA%\Microsoft\WindowsApps\wt.exe` -> AUMID + target `WindowsTerminal.exe`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppExecLinkTarget {
    pub package_family: String,
    pub aumid: String,
    pub exe_path: PathBuf,
}

/// Pure parser for a raw Win32 `REPARSE_DATA_BUFFER` containing `IO_REPARSE_TAG_APPEXECLINK`
/// (`0x8000001B`): `[ReparseTag:4][ReparseDataLength:2][Reserved:2][Version:4][UTF16 Strings...]`.
pub fn parse_app_exec_link_buffer(buf: &[u8]) -> Option<AppExecLinkTarget> {
    if buf.len() < 12 {
        return None;
    }
    let tag = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if tag != IO_REPARSE_TAG_APPEXECLINK {
        return None;
    }
    let data_len = u16::from_le_bytes([buf[4], buf[5]]) as usize;
    let payload_end = buf.len().min(8 + data_len);
    if payload_end <= 12 {
        return None;
    }

    let mut pos = 12usize;
    let mut parts = Vec::with_capacity(3);
    while pos + 1 < payload_end && parts.len() < 3 {
        let mut units = Vec::new();
        while pos + 1 < payload_end {
            let w = u16::from_le_bytes([buf[pos], buf[pos + 1]]);
            pos += 2;
            if w == 0 {
                break;
            }
            units.push(w);
        }
        parts.push(String::from_utf16_lossy(&units));
    }

    let package_family = parts.first().cloned().unwrap_or_default();
    let aumid = parts.get(1).cloned().unwrap_or_default();
    let exe_str = parts.get(2).cloned().unwrap_or_default();
    if aumid.is_empty() && exe_str.is_empty() {
        return None;
    }
    Some(AppExecLinkTarget {
        package_family,
        aumid,
        exe_path: PathBuf::from(exe_str),
    })
}

/// Resolves a `WindowsApps` execution alias reparse point (`AppExecLink`, `0x8000001B`) into
/// its backing AUMID and target executable path using `FSCTL_GET_REPARSE_POINT`.
pub fn resolve_app_exec_alias(path: &Path) -> Option<AppExecLinkTarget> {
    let wide = HSTRING::from(path.as_os_str());
    let attrs = unsafe { GetFileAttributesW(&wide) };
    if attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0 {
        return None;
    }
    let handle = open_reparse_point_handle(path)?;
    let mut buf = [0u8; 4096];
    let mut bytes_returned: u32 = 0;
    let ok = unsafe {
        DeviceIoControl(
            handle.0,
            FSCTL_GET_REPARSE_POINT_CODE,
            None,
            0,
            Some(buf.as_mut_ptr() as *mut c_void),
            buf.len() as u32,
            Some(&mut bytes_returned),
            None,
        )
    };
    if ok.is_err() || bytes_returned < 12 {
        return None;
    }
    parse_app_exec_link_buffer(&buf[..bytes_returned as usize])
}

fn parse_u32_after_marker(haystack: &str, marker: &str) -> Option<u32> {
    let pos = haystack.find(marker)?;
    let digits: String = haystack[pos + marker.len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u32>().ok()
    }
}

/// Selects the sharpest UWP/MSIX MRT logo asset matching `base_logo_path`, strongly preferring
/// `altform-unplated` transparent dark-mode variants at highest `targetsize` (`<= 256px` sweet spot)
/// or `scale`, while rejecting high-contrast `contrast-black` / `contrast-white` tiles.
pub fn select_best_mrt_logo_candidate(base_logo_path: &Path) -> Option<PathBuf> {
    let parent = base_logo_path.parent()?;
    let stem_lower = base_logo_path.file_stem()?.to_str()?.to_ascii_lowercase();
    let ext_lower = base_logo_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    if stem_lower.is_empty() || !parent.exists() {
        return None;
    }

    let entries = std::fs::read_dir(parent).ok()?;
    let mut best: Option<(i32, PathBuf)> = None;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let fname_lower = fname.to_ascii_lowercase();
        let entry_ext_ok = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(&ext_lower));
        if !entry_ext_ok || !fname_lower.starts_with(&stem_lower) {
            continue;
        }
        if fname_lower.contains("contrast-black") || fname_lower.contains("contrast-white") {
            continue;
        }

        let mut score: i32 = 0;
        if fname_lower.contains("altform-unplated") {
            score += 10_000;
        } else if fname_lower.contains("altform-lightunplated") {
            score += 6_000;
        }
        if let Some(ts) = parse_u32_after_marker(&fname_lower, "targetsize-") {
            let pts = if ts <= 256 {
                (ts * 20) as i32
            } else {
                (256 * 20 - ts.saturating_sub(256)) as i32
            };
            score += pts.max(0);
        } else if let Some(sc) = parse_u32_after_marker(&fname_lower, "scale-") {
            score += (sc * 5) as i32;
        } else {
            score += 100;
        }

        if best.as_ref().is_none_or(|(best_score, _)| score > *best_score) {
            best = Some((score, p));
        }
    }

    best.map(|(_, p)| p)
        .or_else(|| base_logo_path.is_file().then(|| base_logo_path.to_path_buf()))
}

fn parse_manifest_square44_logo(manifest_xml: &str) -> Option<String> {
    let key = "Square44x44Logo=\"";
    let idx = manifest_xml.find(key)?;
    let rest = &manifest_xml[idx + key.len()..];
    let end = rest.find('"')?;
    let val = rest[..end].trim();
    (!val.is_empty()).then(|| val.to_string())
}

fn extract_uwp_unplated_icon_raw(aumid: &str) -> Option<IconRgba> {
    let trimmed = aumid.trim();
    if trimmed.is_empty() || !trimmed.contains('!') {
        return None;
    }
    let _com = ComGuard::init_sta();
    let apps_uri = format!(r"shell:AppsFolder\{trimmed}");
    let wide = HSTRING::from(apps_uri.as_str());
    let item: IShellItem2 = unsafe { SHCreateItemFromParsingName(&wide, None) }.ok()?;
    let store: IPropertyStore = unsafe { item.GetPropertyStore(GPS_DEFAULT) }.ok()?;

    let pkg_dir_str = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_PACKAGE_INSTALL_PATH) }
        .ok()
        .map(|p| p.to_string())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    let pkg_dir = PathBuf::from(&pkg_dir_str);

    let logo_rel = unsafe { store.GetValue(&PKEY_TILE_SMALL_LOGO_PATH) }
        .ok()
        .map(|p| p.to_string())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let manifest = std::fs::read_to_string(pkg_dir.join("AppxManifest.xml")).ok()?;
            parse_manifest_square44_logo(&manifest)
        })?;

    let base_logo = pkg_dir.join(logo_rel.replace('/', "\\"));
    let chosen = select_best_mrt_logo_candidate(&base_logo)?;
    let bytes = std::fs::read(&chosen).ok()?;
    let decoded = decode_largest_ico_or_image_bytes(&bytes).ok()?;
    icon_has_visible_pixels(&decoded).then_some(decoded)
}

/// Extracts an unplated high-DPI icon directly from a UWP/MSIX package's MRT PNG assets
/// via `shell:AppsFolder\<aumid>` (`PKEY_AppUserModel_PackageInstallPath` + `PKEY_Tile_SmallLogoPath`
/// or `AppxManifest.xml` fallback), avoiding Xbox/System plated tile backgrounds.
pub fn extract_uwp_unplated_icon(aumid: &str, target_px: u32) -> Option<IconRgba> {
    let raw = extract_uwp_unplated_icon_raw(aumid)?;
    Some(finalize_app_icon(raw, target_px))
}

/// Fallback path: extracts a window's icon via `SendMessageTimeoutW(WM_GETICON)` (strictly
/// `SMTO_ABORTIFHUNG` with `<= 40 ms` timeout) and `InternalGetWindowIcon` /
/// `GetClassLongPtrW(GCLP_HICON / GCLP_HICONSM)`, converting it cleanly into premultiplied RGBA8.
///
/// Note: `HICON` handles returned by `WM_GETICON` / `GetClassLongPtrW` are owned by the target
/// window/class and are NOT destroyed, while `GetIconInfo`'s `hbmColor` and `hbmMask` bitmaps
/// ARE owned by the caller and freed via RAII `DeleteObject` guards.
pub fn extract_icon_from_hwnd(hwnd: isize) -> Result<IconRgba> {
    if hwnd == 0 {
        return Err(ShellWin32Error::NotFound("null HWND".into()));
    }
    let h = HWND(hwnd as *mut c_void);

    let mut raw_icon: usize = 0;
    for icon_kind in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
        let mut res: usize = 0;
        let ok = unsafe {
            SendMessageTimeoutW(
                h,
                WM_GETICON,
                WPARAM(icon_kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                WM_GETICON_TIMEOUT_MS,
                Some(&mut res),
            )
        };
        if ok.0 == 0 {
            // Timed out, hung, or cross-IL blocked: stop sending further WM_GETICON messages
            // (capping worst-case wait at WM_GETICON_TIMEOUT_MS <= 40 ms) and fall through to
            // message-free InternalGetWindowIcon / GetClassLongPtrW.
            break;
        }
        if res != 0 {
            raw_icon = res;
            break;
        }
    }

    if raw_icon == 0
        && let Some(internal_get_window_icon) = internal_get_window_icon_fn()
    {
        // UIPI silently blocks `WM_GETICON` to elevated windows (e.g. `Argus-admin`, installers);
        // read the window icon directly from win32k the way the shell does.
        for icon_kind in [ICON_BIG, ICON_SMALL2] {
            let owned = unsafe { internal_get_window_icon(h, icon_kind) };
            if !owned.0.is_null() {
                let _guard = OwnedHIcon(owned);
                if let Ok(icon) = hicon_to_rgba(owned) {
                    return Ok(icon);
                }
            }
        }
    }
    if raw_icon == 0 {
        raw_icon = unsafe { GetClassLongPtrW(h, GCLP_HICON) };
    }
    if raw_icon == 0 {
        raw_icon = unsafe { GetClassLongPtrW(h, GCLP_HICONSM) };
    }
    if raw_icon == 0 {
        return Err(ShellWin32Error::NotFound(format!(
            "no HICON available for HWND {hwnd:#x}"
        )));
    }

    hicon_to_rgba(HICON(raw_icon as *mut c_void))
}

/// Converts a valid Win32 `HICON` handle into premultiplied RGBA8 pixels without
/// taking ownership of `hicon` (caller remains responsible for `DestroyIcon` if owned).
pub(crate) fn hicon_to_rgba(hicon: HICON) -> Result<IconRgba> {
    let icon_info = OwnedIconInfo::from_hicon(hicon)?;
    let dc = OwnedScreenDc::acquire()?;

    if !icon_info.color.0.0.is_null() {
        let (width, height, color_bgra) = read_hbitmap_bgra(dc.0, icon_info.color.0)?;
        let has_native_alpha = color_bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
        if !has_native_alpha {
            let dual_side = width.max(height).clamp(16, 256);
            if let Ok(dual_rgba) = hicon_to_rgba_dual_bg(hicon, dual_side) {
                return Ok(dual_rgba);
            }
        }
        let mask_bgra = if !icon_info.mask.0.0.is_null() {
            read_hbitmap_bgra(dc.0, icon_info.mask.0)
                .ok()
                .filter(|(mw, mh, _)| *mw == width && *mh == height)
                .map(|(_, _, data)| data)
        } else {
            None
        };
        let pixels = bgra_to_premultiplied_rgba(&color_bgra, mask_bgra.as_deref());
        return Ok(pad_rgba_to_square(width, height, pixels));
    }

    // Monochrome icon: hbmMask contains AND mask (top half) and XOR mask (bottom half).
    if !icon_info.mask.0.0.is_null() {
        let (width, full_height, mask_all) = read_hbitmap_bgra(dc.0, icon_info.mask.0)?;
        let height = (full_height / 2).max(1);
        let half_bytes = (width as usize) * (height as usize) * 4;
        if mask_all.len() >= half_bytes * 2 {
            let and_mask = &mask_all[..half_bytes];
            let xor_mask = &mask_all[half_bytes..half_bytes * 2];
            let mut pixels = Vec::with_capacity(half_bytes);
            for (&a_px, &x_px) in and_mask
                .as_chunks::<4>()
                .0
                .iter()
                .zip(xor_mask.as_chunks::<4>().0.iter())
            {
                let opaque = a_px[0] == 0;
                if opaque {
                    let v = x_px[0];
                    pixels.extend_from_slice(&[v, v, v, 255]);
                } else {
                    pixels.extend_from_slice(&[0, 0, 0, 0]);
                }
            }
            return Ok(pad_rgba_to_square(width, height, pixels));
        }
    }

    Err(ShellWin32Error::InvalidState(
        "HICON contained neither color nor mask bitmap".into(),
    ))
}

/// Returns `true` iff `icon` has valid dimensions/buffer length and at least one pixel whose
/// premultiplied alpha strictly exceeds `min_alpha`.
#[inline]
pub(crate) fn icon_has_visible_alpha_above(icon: &IconRgba, min_alpha: u8) -> bool {
    let expected = (icon.width as usize)
        .checked_mul(icon.height as usize)
        .and_then(|n| n.checked_mul(4));
    if icon.width == 0 || icon.height == 0 || expected != Some(icon.pixels.len()) {
        return false;
    }
    icon.pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[3] > min_alpha)
}

/// 3-state real-time `HICON` decoder for Windows System Tray icons (`TRAYDATA.hIcon` /
/// `NOTIFYICONDATA.hIcon`):
///
/// 1. [`TrayIconFrame::InvalidOrMissing`]: `hicon == NULL`, or `GetIconInfo` / `DrawIconEx`
///    returns `FALSE` (invalid or destroyed handle).
/// 2. [`TrayIconFrame::Visible`]: `GetIconInfo` succeeds AND either 32bpp `hbmColor` carries
///    native pixels with `alpha > 4` or dual-backdrop `DrawIconEx(DI_NORMAL)` onto pure black
///    `(0,0,0)` + pure white `(255,255,255)` succeeds (`TRUE`) with at least one pixel `alpha > 4`.
/// 3. [`TrayIconFrame::IntentionalBlank`]: `hicon != NULL` AND `GetIconInfo` + dual-backdrop
///    `DrawIconEx(DI_NORMAL)` both succeed (`TRUE`), yet all decoded pixels have `alpha <= 4`
///    (e.g. WeChat / QQ / Feishu unread blink-off frame).
///
/// All GDI objects (`hbmColor`, `hbmMask`, `HDC`, `HBITMAP`) are immediately freed via RAII guards
/// before returning. Never applies AppsLauncher white squircle plates.
pub(crate) fn decode_hicon_3state(hicon: HICON, target_px: u32) -> crate::tray::TrayIconFrame {
    use crate::tray::{TRAY_ICON_VISIBLE_ALPHA_THRESHOLD, TrayIconFrame};

    if hicon.0.is_null() {
        return TrayIconFrame::InvalidOrMissing;
    }

    // Validate handle via `GetIconInfo`; RAII `OwnedIconInfo` frees `hbmColor` & `hbmMask` on drop.
    let Ok(icon_info) = OwnedIconInfo::from_hicon(hicon) else {
        return TrayIconFrame::InvalidOrMissing;
    };
    let clamped_px = target_px.clamp(16, 256);

    // Fast path: 32bpp ARGB `hbmColor` carrying native visible alpha (`> 4`).
    if !icon_info.color.0.0.is_null()
        && let Ok(dc) = OwnedScreenDc::acquire()
        && let Ok((width, height, color_bgra)) = read_hbitmap_bgra(dc.0, icon_info.color.0)
    {
        let has_native_visible_alpha = color_bgra
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[3] > TRAY_ICON_VISIBLE_ALPHA_THRESHOLD);
        if has_native_visible_alpha {
            let mask_bgra = if !icon_info.mask.0.0.is_null() {
                read_hbitmap_bgra(dc.0, icon_info.mask.0)
                    .ok()
                    .filter(|(mw, mh, _)| *mw == width && *mh == height)
                    .map(|(_, _, data)| data)
            } else {
                None
            };
            let pixels = bgra_to_premultiplied_rgba(&color_bgra, mask_bgra.as_deref());
            let icon = pad_rgba_to_square(width, height, pixels);
            if icon_has_visible_alpha_above(&icon, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD) {
                let scaled = crate::tray::downscale_icon_rgba(icon, clamped_px);
                if icon_has_visible_alpha_above(&scaled, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD) {
                    return TrayIconFrame::Visible(scaled);
                }
            }
        }
    }

    // Dual-backdrop `DrawIconEx(DI_NORMAL)` onto pure black `(0,0,0)` & pure white `(255,255,255)`:
    // recovers legacy XOR/AND masked icons AND authoritatively proves `IntentionalBlank` when both
    // GDI draws return `TRUE` yet every pixel stays transparent (`alpha <= 4`).
    match hicon_to_rgba_dual_bg(hicon, clamped_px) {
        Ok(dual_rgba) => {
            if icon_has_visible_alpha_above(&dual_rgba, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD) {
                TrayIconFrame::Visible(dual_rgba)
            } else {
                TrayIconFrame::IntentionalBlank
            }
        }
        Err(_) => TrayIconFrame::InvalidOrMissing,
    }
}

/// Extracts a raw, **unplated** (zero AppsLauncher white squircle plate) static fallback icon for
/// Stage C tray recovery (`TrayIconFrame::InvalidOrMissing` when `!slot.has_ever_had_visible_icon`):
///
/// 1. `extract_icon_from_hwnd(owner_hwnd)` (`WM_GETICON` -> `InternalGetWindowIcon` ->
///    `GetClassLongPtrW(GCLP_HICON / GCLP_HICONSM)`),
/// 2. Raw PE / `SHGetFileInfoW` / `IShellItemImageFactory` extraction from `exe_path`.
pub(crate) fn extract_tray_stage_c_fallback_icon(
    owner_hwnd: isize,
    exe_path: Option<&Path>,
    target_px: u32,
) -> Option<IconRgba> {
    use crate::tray::TRAY_ICON_VISIBLE_ALPHA_THRESHOLD;

    let clamped_px = target_px.clamp(16, 256);
    if owner_hwnd != 0
        && let Ok(icon) = extract_icon_from_hwnd(owner_hwnd)
        && icon_has_visible_alpha_above(&icon, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD)
    {
        let scaled = crate::tray::downscale_icon_rgba(icon.pad_to_square(), clamped_px);
        if icon_has_visible_alpha_above(&scaled, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD) {
            return Some(scaled);
        }
    }

    let path = exe_path.filter(|p| !p.as_os_str().is_empty())?;
    let raw_str = path.to_string_lossy();
    let expanded = if raw_str.contains('%') {
        expand_env_strings(&raw_str)
    } else {
        raw_str.into_owned()
    };
    let normalized = normalize_shell_parsing_path(Path::new(&expanded));
    if normalized.is_empty() {
        return None;
    }
    let norm_path = Path::new(&normalized);
    let ext = norm_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let extract_px = clamped_px.max(32);
    let raw_opt = if matches!(ext.as_str(), "exe" | "dll" | "cpl" | "scr" | "icl") {
        resolve_app_exec_alias(norm_path)
            .filter(|alias| alias.exe_path.exists())
            .and_then(|alias| extract_pe_icon_raw(&alias.exe_path, 0, extract_px))
            .or_else(|| {
                norm_path
                    .exists()
                    .then(|| extract_pe_icon_raw(norm_path, 0, extract_px))
                    .flatten()
            })
            .or_else(|| try_extract_icon_via_shgetfileinfo_raw(&normalized))
    } else {
        try_extract_icon_via_shgetfileinfo_raw(&normalized)
    }
    .or_else(|| {
        let _com = ComGuard::init_sta();
        extract_icon_from_shell_item_raw(&normalized, extract_px as i32).ok()
    });

    raw_opt.and_then(|raw| {
        if !icon_has_visible_alpha_above(&raw, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD) {
            return None;
        }
        let scaled = crate::tray::downscale_icon_rgba(raw.pad_to_square(), clamped_px);
        icon_has_visible_alpha_above(&scaled, TRAY_ICON_VISIBLE_ALPHA_THRESHOLD).then_some(scaled)
    })
}

/// Lossless 3-state decode chain for one-shot diagnostic tray enumeration (`--list-tray`):
///
/// 1. **Phases A & B** — [`decode_hicon_3state`]: `Visible(icon)` returns `Some(icon)`;
///    `IntentionalBlank` returns `None` immediately (**never** falling back to Stage C `.exe`).
/// 2. **Phase C** — `InvalidOrMissing` ONLY: calls [`extract_tray_stage_c_fallback_icon`]
///    (unplated, zero AppsLauncher white squircle plates).
pub(crate) fn decode_hicon_with_fallback(
    hicon: HICON,
    owner_hwnd: isize,
    exe_path: Option<&Path>,
    target_px: u32,
) -> Option<IconRgba> {
    match decode_hicon_3state(hicon, target_px) {
        crate::tray::TrayIconFrame::Visible(icon) => Some(icon),
        crate::tray::TrayIconFrame::IntentionalBlank => None,
        crate::tray::TrayIconFrame::InvalidOrMissing => {
            extract_tray_stage_c_fallback_icon(owner_hwnd, exe_path, target_px)
        }
    }
}

/// Returns `true` when `app_id` looks like an AppUserModelID (`Company.App`, `Pkg_hash!App`) rather
/// than a normalized executable path, a synthetic `hwnd:` key, or a `rune:` virtual id.
pub(crate) fn looks_like_aumid(app_id: &str) -> bool {
    let id = app_id.trim();
    !id.is_empty()
        && id.len() <= 256
        && !id.contains(['\\', '/', ':'])
        && !id.chars().any(char::is_whitespace)
}

/// Extracts the icon Explorer itself shows for an AppUserModelID by binding
/// `shell:AppsFolder\<aumid>` (Start menu / taskbar identity) through `IShellItemImageFactory`.
/// Works for packaged apps and for desktop apps whose Start-menu shortcut carries an explicit
/// `System.AppUserModel.ID` (Tauri / Electron / WinUI apps), even when the process is elevated.
pub fn extract_icon_from_apps_folder(aumid: &str, size: u32) -> Result<IconRgba> {
    if !looks_like_aumid(aumid) {
        return Err(ShellWin32Error::NotFound(format!("'{aumid}' is not an AUMID")));
    }
    let uri = format!(r"shell:AppsFolder\{}", aumid.trim());
    extract_icon_from_path(Path::new(&uri), size)
}

/// Extracts the best Explorer-faithful icon for an indexed application shortcut (`.lnk`, `.url`,
/// `.exe`, or `shell:AppsFolder\...`) used by Apps Launcher and Spotlight.
///
/// - For `.lnk` shortcuts, tries `launch_path` (the `.lnk` itself) FIRST via
///   `IShellItemImageFactory` so Explorer honors custom `IconLocation` + `icon_index`, `%ENV%`
///   expansion, MSI advertised shortcuts, and UWP targets, then falls back to `icon_path`.
/// - For `.url` / other entries, tries `icon_path` FIRST (preserving Steam `.url` `IconFile=*.ico`)
///   then falls back to `launch_path`.
/// - Automatically resolves `WindowsApps` `AppExecLink` execution aliases to UWP unplated assets.
pub fn extract_icon_for_shortcut(
    icon_path: Option<&Path>,
    launch_path: Option<&Path>,
    size: u32,
) -> Result<IconRgba> {
    let try_one = |p: &Path| -> Option<IconRgba> {
        if let Some(alias) = resolve_app_exec_alias(p) {
            if !alias.aumid.is_empty()
                && let Some(uwp) = extract_uwp_unplated_icon(&alias.aumid, size)
            {
                return Some(uwp);
            }
            if let Ok(ic) = extract_icon_from_path(&alias.exe_path, size) {
                return Some(ic);
            }
        }
        extract_icon_from_path(p, size).ok()
    };

    let icon_is_distinct_override = icon_path.is_some_and(|ip| {
        launch_path.is_none_or(|lp| !paths_match_ascii_ci(ip, lp))
            && ip.exists()
            && ip
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| {
                    e.eq_ignore_ascii_case("ico")
                        || e.eq_ignore_ascii_case("png")
                        || e.eq_ignore_ascii_case("lnk")
                        || e.eq_ignore_ascii_case("url")
                })
    });

    let launch_is_shortcut = launch_path
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"));

    // Prefer an explicit distinct custom icon override (`.ico`/`.lnk`/`.url`) when provided,
    // otherwise try `.lnk`/`.url` `launch_path` first so the 4-tier extractor honors `IconLocation`
    // + `IconIndex` (positive/negative resource IDs), `ExpandEnvironmentStringsW`, `.ico` 256px PNG
    // frame decoding, and Squirrel `Update.exe` penetration.
    let ordered: [Option<&Path>; 2] = if icon_is_distinct_override {
        [icon_path, launch_path]
    } else if launch_is_shortcut {
        [launch_path, icon_path]
    } else {
        [icon_path, launch_path]
    };

    let mut tried_first: Option<&Path> = None;
    for cand in ordered.into_iter().flatten() {
        if tried_first == Some(cand) {
            continue;
        }
        tried_first = Some(cand);
        if let Some(icon) = try_one(cand) {
            return Ok(icon);
        }
    }

    Err(ShellWin32Error::NotFound(
        "could not extract shortcut icon from icon_path or launch_path".into(),
    ))
}

/// Extracts the best available High-DPI icon for a [`DockAppEntry`], trying:
/// 1. UWP / MSIX `altform-unplated` MRT PNG assets (from `app_id` or `AppExecLink` alias)
/// 2. `launch_path` (e.g. `.lnk` shortcut — preserves custom shortcut & UWP icons)
/// 3. Resolved `AppExecLink` target / `exe_path` via `IShellItemImageFactory`
/// 4. Explorer's own AppsFolder identity (`shell:AppsFolder\<AUMID>`)
/// 5. Live window `HICON` fallback via `WM_GETICON` / `InternalGetWindowIcon` / `GetClassLongPtrW`
pub fn extract_icon_for_app(entry: &DockAppEntry, size: u32) -> Result<IconRgba> {
    if entry.app_id.contains('!')
        && let Some(uwp_icon) = extract_uwp_unplated_icon(&entry.app_id, size)
    {
        return Ok(uwp_icon);
    }
    if let Some(exe) = &entry.exe_path
        && let Some(alias) = resolve_app_exec_alias(exe)
    {
        if !alias.aumid.is_empty()
            && let Some(uwp_icon) = extract_uwp_unplated_icon(&alias.aumid, size)
        {
            return Ok(uwp_icon);
        }
        if let Ok(icon) = extract_icon_from_path(&alias.exe_path, size) {
            return Ok(icon);
        }
    }
    if let Some(launch) = &entry.launch_path
        && let Ok(icon) = extract_icon_from_path(launch, size)
    {
        return Ok(icon);
    }
    if let Some(exe) = &entry.exe_path
        && entry.launch_path.as_deref() != Some(exe.as_path())
        && let Ok(icon) = extract_icon_from_path(exe, size)
    {
        return Ok(icon);
    }
    if let Ok(icon) = extract_icon_from_apps_folder(&entry.app_id, size) {
        return Ok(icon);
    }
    for &hwnd in &entry.hwnds {
        if let Ok(icon) = extract_icon_from_hwnd(hwnd) {
            return Ok(finalize_app_icon(icon, size));
        }
    }
    Err(ShellWin32Error::NotFound(format!(
        "could not extract icon for '{}'",
        entry.title
    )))
}

// ---------------------------------------------------------------------------
// Offline Squircle Icon Tiles (`n = 4.0`) & Custom Icon Fitting / File Picker
// ---------------------------------------------------------------------------

/// Input item for [`normalize_icons_batch_parallel`] (pure-CPU RGBA normalization pipeline).
#[derive(Debug, Clone)]
pub struct RawIconBatchItem {
    /// Raw premultiplied RGBA8 icon bitmap.
    pub icon: IconRgba,
    /// Target square side length in physical pixels (e.g. `256` for Dock, `64` for Spotlight).
    pub target_px: u32,
    /// Composite onto a continuous `n = 4.0` macOS squircle tile ([`apply_squircle_tile`]).
    pub apply_squircle: bool,
    /// Build full `2×2` box-filtered premultiplied mipmap chain (`N -> N/2 -> ... -> 1`).
    pub build_mipmaps: bool,
}

/// Output item produced by [`normalize_icons_batch_parallel`] in exact input order.
#[derive(Debug, Clone)]
pub struct NormalizedIconBatchOutput {
    /// Base normalized (and optionally squircle-tiled) premultiplied RGBA8 icon at `target_px`.
    pub icon: IconRgba,
    /// Full `2×2` box-filtered mipmap chain starting with `icon` (`[icon]` when `build_mipmaps` is `false`).
    pub mipmaps: Vec<IconRgba>,
}

/// Pure-CPU helper building the `2×2` box-filtered premultiplied RGBA mipmap chain down to `1×1`.
pub fn build_icon_mipmap_chain(base: IconRgba) -> Vec<IconRgba> {
    let mut chain = Vec::new();
    let mut cur = base;
    loop {
        let w = cur.width;
        let h = cur.height;
        let next = if w > 1 || h > 1 {
            Some(downscale_2x2_box_rgba(w, h, &cur.pixels))
        } else {
            None
        };
        chain.push(cur);
        match next {
            Some(n) => cur = n,
            None => break,
        }
    }
    chain
}

/// Normalizes a batch of decoded RGBA icons in parallel via `windows_threading::for_each`,
/// executing pure-CPU bounding-box crop + [`normalize_icon_to_square`], optional
/// [`apply_squircle_tile`], fast downscaling, and optional `2×2` box mipmap generation while
/// preserving exact input ordering.
///
/// **MTA/STA safety:** Strictly pure CPU pixel math — never touches COM, WinRT, or GDI.
pub fn normalize_icons_batch_parallel(
    items: Vec<RawIconBatchItem>,
) -> Vec<NormalizedIconBatchOutput> {
    if items.is_empty() {
        return Vec::new();
    }
    let mut outputs: Vec<Option<NormalizedIconBatchOutput>> =
        (0..items.len()).map(|_| None).collect();

    windows_threading::for_each(outputs.iter_mut().zip(items), |(slot, item)| {
        let target_px = item.target_px.max(16);
        let squared = normalize_icon_to_square(item.icon.width, item.icon.height, item.icon.pixels);
        let final_icon = if item.apply_squircle {
            apply_squircle_tile(&squared, target_px)
        } else if squared.width != target_px || squared.height != target_px {
            downscale_icon_rgba_fast(squared, target_px)
        } else {
            squared
        };
        let (icon, mipmaps) = if item.build_mipmaps {
            let chain = build_icon_mipmap_chain(final_icon);
            let base = chain[0].clone();
            (base, chain)
        } else {
            let base = final_icon.clone();
            (base, vec![final_icon])
        };
        *slot = Some(NormalizedIconBatchOutput { icon, mipmaps });
    });

    outputs
        .into_iter()
        .map(|slot| slot.expect("every batch slot populated by windows_threading::for_each"))
        .collect()
}

/// Evaluates exact Euclidean pixel signed distance to a centered `n = 4.0` continuous superellipse
/// of half-extent `radius` (`< 0` inside, `0` on boundary, `> 0` outside).
#[inline]
fn squircle_signed_dist_px(px: f32, py: f32, cx: f32, cy: f32, radius: f32) -> f32 {
    let u = ((px - cx).abs() / radius).max(0.0);
    let v = ((py - cy).abs() / radius).max(0.0);
    if u < 1e-6 && v < 1e-6 {
        return -radius;
    }
    let u2 = u * u;
    let v2 = v * v;
    let u4 = u2 * u2;
    let v4 = v2 * v2;
    let p4 = u4 + v4;
    let f = p4.powf(1.0 / SQUIRCLE_EXPONENT);
    let grad = (u4 * u2 + v4 * v2).sqrt() / p4.powf(0.75);
    (f - 1.0) * radius / grad.max(0.5)
}

/// Evaluates analytic pixel-area coverage for the `n = 4.0` continuous squircle at pixel center
/// `(px, py)`. Uses exact 4x4 subpixel supersampling on boundary pixels (`|sd| < 1.5`) so high-
/// curvature superellipse corners are completely free of stair-stepping.
#[inline]
fn squircle_pixel_coverage(px: f32, py: f32, cx: f32, cy: f32, radius: f32, sd_center: f32) -> f32 {
    if sd_center <= -1.5 {
        return 1.0;
    }
    if sd_center >= 1.5 {
        return 0.0;
    }
    const OFFSETS: [f32; 4] = [-0.375, -0.125, 0.125, 0.375];
    let mut inside = 0u32;
    for &oy in &OFFSETS {
        let sy = py + oy;
        for &ox in &OFFSETS {
            if squircle_signed_dist_px(px + ox, sy, cx, cy, radius) <= 0.0 {
                inside += 1;
            }
        }
    }
    inside as f32 * (1.0 / 16.0)
}

#[inline]
fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let v = max;
    let s = if max > 1e-6 { delta / max } else { 0.0 };
    let h = if delta <= 1e-6 {
        0.0
    } else if (max - r).abs() <= 1e-6 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() <= 1e-6 {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    (h.rem_euclid(360.0), s, v)
}

#[inline]
fn hsv_to_rgb(h_deg: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h = h_deg.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    (r1 + m, g1 + m, b1 + m)
}

#[derive(Clone, Copy)]
struct PixelBBox {
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
}

/// Bilinearly samples a premultiplied RGBA8 image at floating-point pixel coordinates `(fx, fy)`
/// clamped inside `bbox`, returning premultiplied `[r, g, b, a]` in `0.0..=1.0`.
fn sample_premul_bilinear(
    pixels: &[u8],
    width: u32,
    fx: f32,
    fy: f32,
    bbox: PixelBBox,
) -> [f32; 4] {
    let cx = fx.clamp(bbox.min_x as f32, bbox.max_x as f32);
    let cy = fy.clamp(bbox.min_y as f32, bbox.max_y as f32);
    let x0 = (cx.floor() as u32).clamp(bbox.min_x, bbox.max_x);
    let y0 = (cy.floor() as u32).clamp(bbox.min_y, bbox.max_y);
    let x1 = (x0 + 1).min(bbox.max_x);
    let y1 = (y0 + 1).min(bbox.max_y);
    let tx = (cx - x0 as f32).clamp(0.0, 1.0);
    let ty = (cy - y0 as f32).clamp(0.0, 1.0);

    let fetch = |x: u32, y: u32| -> [f32; 4] {
        let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
        [
            pixels[idx] as f32 / 255.0,
            pixels[idx + 1] as f32 / 255.0,
            pixels[idx + 2] as f32 / 255.0,
            pixels[idx + 3] as f32 / 255.0,
        ]
    };

    let p00 = fetch(x0, y0);
    let p10 = fetch(x1, y0);
    let p01 = fetch(x0, y1);
    let p11 = fetch(x1, y1);

    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    [
        p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11,
        p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11,
        p00[2] * w00 + p10[2] * w10 + p01[2] * w01 + p11[2] * w11,
        p00[3] * w00 + p10[3] * w10 + p01[3] * w01 + p11[3] * w11,
    ]
}

/// Samples a premultiplied RGBA8 sub-rectangle with exact area box integration whenever
/// downscaling (`step > 1.1`), eliminating minification aliasing when packing `256px` icons into
/// smaller squircle tiles, and smooth bilinear filtering when near 1:1 or upscaling.
fn sample_premul_filtered(
    pixels: &[u8],
    width: u32,
    fx: f32,
    fy: f32,
    step_x: f32,
    step_y: f32,
    bbox: PixelBBox,
) -> [f32; 4] {
    if step_x <= 1.1 && step_y <= 1.1 {
        return sample_premul_bilinear(pixels, width, fx, fy, bbox);
    }
    let half_w = step_x.max(1.0) * 0.5;
    let half_h = step_y.max(1.0) * 0.5;
    let min_xf = bbox.min_x as f32;
    let min_yf = bbox.min_y as f32;
    let max_xf = (bbox.max_x + 1) as f32;
    let max_yf = (bbox.max_y + 1) as f32;
    // `fx, fy` are in pixel-center index coordinates `[min_x..=max_x]`; shift by `+0.5` into
    // `[min_x..=max_x+1]` pixel-edge space for exact area overlap integration.
    let cx = fx + 0.5;
    let cy = fy + 0.5;
    let x0 = (cx - half_w).clamp(min_xf, max_xf);
    let x1 = (cx + half_w).clamp(min_xf, max_xf);
    let y0 = (cy - half_h).clamp(min_yf, max_yf);
    let y1 = (cy + half_h).clamp(min_yf, max_yf);
    if x1 <= x0 + 1e-5 || y1 <= y0 + 1e-5 {
        return sample_premul_bilinear(pixels, width, fx, fy, bbox);
    }
    let sx0 = (x0.floor() as u32).clamp(bbox.min_x, bbox.max_x);
    let sx1 = ((x1.ceil() as u32).saturating_sub(1)).clamp(sx0, bbox.max_x);
    let sy0 = (y0.floor() as u32).clamp(bbox.min_y, bbox.max_y);
    let sy1 = ((y1.ceil() as u32).saturating_sub(1)).clamp(sy0, bbox.max_y);

    let mut acc = [0.0f32; 4];
    let mut weight_sum = 0.0f32;
    let w_usize = width as usize;
    for sy in sy0..=sy1 {
        let wy = ((sy + 1) as f32).min(y1) - (sy as f32).max(y0);
        if wy <= 0.0 {
            continue;
        }
        let row_base = (sy as usize) * w_usize * 4;
        for sx in sx0..=sx1 {
            let wx = ((sx + 1) as f32).min(x1) - (sx as f32).max(x0);
            if wx <= 0.0 {
                continue;
            }
            let w = wx * wy;
            let idx = row_base + (sx as usize) * 4;
            acc[0] += (pixels[idx] as f32 / 255.0) * w;
            acc[1] += (pixels[idx + 1] as f32 / 255.0) * w;
            acc[2] += (pixels[idx + 2] as f32 / 255.0) * w;
            acc[3] += (pixels[idx + 3] as f32 / 255.0) * w;
            weight_sum += w;
        }
    }
    if weight_sum <= 1e-6 {
        return sample_premul_bilinear(pixels, width, fx, fy, bbox);
    }
    let inv = 1.0 / weight_sum;
    [acc[0] * inv, acc[1] * inv, acc[2] * inv, acc[3] * inv]
}

/// Samples a 12-bin hue histogram across opaque pixels (`alpha > 128`) in `[min_x..=max_x] x [min_y..=max_y]`
/// (`sat >= 0.35`, chromatic coverage `>= 8%`), returning `Some(dominant_hue_deg)` for chromatic glyphs
/// or `None` for achromatic glyphs (which fall back to the neutral `#FFFFFF -> #E6E7EC` gradient).
fn sample_dominant_hue_deg(
    straight_rgba: &[u8],
    width: u32,
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
) -> Option<f32> {
    let mut bin_weight = [0.0f32; 12];
    let mut bin_sin = [0.0f32; 12];
    let mut bin_cos = [0.0f32; 12];
    let mut total_opaque = 0u32;
    let mut chromatic_count = 0u32;

    let w_usize = width as usize;
    for y in min_y..=max_y {
        let row_base = (y as usize) * w_usize * 4;
        for x in min_x..=max_x {
            let idx = row_base + (x as usize) * 4;
            let a = straight_rgba[idx + 3];
            if a <= 128 {
                continue;
            }
            total_opaque += 1;
            let r = straight_rgba[idx] as f32 / 255.0;
            let g = straight_rgba[idx + 1] as f32 / 255.0;
            let b = straight_rgba[idx + 2] as f32 / 255.0;
            let (h_deg, s, v) = rgb_to_hsv(r, g, b);
            if s >= 0.35 && v >= 0.15 {
                chromatic_count += 1;
                let bin = ((h_deg / 30.0).floor() as usize).min(11);
                let weight = s * (0.4 + 0.6 * v);
                let rad = h_deg.to_radians();
                bin_weight[bin] += weight;
                bin_sin[bin] += rad.sin() * weight;
                bin_cos[bin] += rad.cos() * weight;
            }
        }
    }

    if total_opaque == 0 || (chromatic_count as f32) / (total_opaque as f32) < 0.08 {
        return None;
    }

    let (best_bin, &best_w) = bin_weight
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.total_cmp(b))?;
    if best_w <= 0.0 {
        return None;
    }
    let mean_deg = bin_sin[best_bin]
        .atan2(bin_cos[best_bin])
        .to_degrees()
        .rem_euclid(360.0);
    Some(mean_deg)
}

/// Normalizes an extracted application icon offline onto a continuous `n = 4.0` squircle tile
/// (`SQUIRCLE_EXPONENT = 4.0`) at `out_px x out_px` premultiplied RGBA8:
///
/// 1. Computes opaque bounding box (`alpha > 40`) and fill ratio (`alpha > 200`):
///    - **Full-bleed square (`aspect_diff <= 0.08 && fill > 0.84`):** crops directly into the
///      centered `n = 4.0` squircle mask with unified drop shadow and `1.5px` top-lit specular rim.
///    - **Irregular transparent silhouette:** samples a 12-bin hue histogram (`sat >= 0.35`,
///      `>= 8%` coverage) to synthesize a soft vertical tinted gradient tile (`10%` top tint ->
///      `26%` bottom tint; neutral `#FFFFFF -> #E6E7EC` fallback for achromatic glyphs), composites
///      the cropped glyph centered at `76%` scale preserving aspect ratio, and adds the `1.5px`
///      top-lit specular rim.
pub fn apply_squircle_tile(src: &IconRgba, out_px: u32) -> IconRgba {
    let size = out_px.max(16);
    let expected = (src.width as usize)
        .checked_mul(src.height as usize)
        .and_then(|n| n.checked_mul(4));
    if src.width == 0 || src.height == 0 || expected != Some(src.pixels.len()) {
        return IconRgba {
            width: size,
            height: size,
            pixels: vec![0u8; (size as usize) * (size as usize) * 4],
        };
    }

    let straight = src.to_straight_rgba();
    let mut min_x = src.width;
    let mut min_y = src.height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    let sw = src.width as usize;
    for y in 0..src.height {
        let row_base = (y as usize) * sw * 4;
        for x in 0..src.width {
            if straight[row_base + (x as usize) * 4 + 3] > 40 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    if !found {
        return IconRgba {
            width: size,
            height: size,
            pixels: vec![0u8; (size as usize) * (size as usize) * 4],
        };
    }

    let bw = (max_x - min_x + 1) as f32;
    let bh = (max_y - min_y + 1) as f32;
    let aspect_diff = (bw - bh).abs() / bw.max(bh);

    let mut opaque_200 = 0u32;
    for y in min_y..=max_y {
        let row_base = (y as usize) * sw * 4;
        for x in min_x..=max_x {
            if straight[row_base + (x as usize) * 4 + 3] > 200 {
                opaque_200 += 1;
            }
        }
    }
    let fill = opaque_200 as f32 / (bw * bh);
    let is_full_bleed_square = aspect_diff <= 0.08 && fill > 0.84;
    let alpha_at = |x: u32, y: u32| -> u8 {
        straight[((y as usize) * sw + (x as usize)) * 4 + 3]
    };
    let already_rounded_plate = is_full_bleed_square
        && alpha_at(min_x, min_y) <= 16
        && alpha_at(max_x, min_y) <= 16
        && alpha_at(min_x, max_y) <= 16
        && alpha_at(max_x, max_y) <= 16;

    // Gradient endpoints for irregular transparent silhouettes.
    let (grad_top, grad_bot) = if is_full_bleed_square {
        ([1.0f32; 3], [1.0f32; 3])
    } else if let Some(hue_deg) =
        sample_dominant_hue_deg(&straight, src.width, min_x, min_y, max_x, max_y)
    {
        let (hr, hg, hb) = hsv_to_rgb(hue_deg, 0.72, 0.92);
        let top = [
            1.0 + (hr - 1.0) * 0.10,
            1.0 + (hg - 1.0) * 0.10,
            1.0 + (hb - 1.0) * 0.10,
        ];
        let base_bot = [238.0 / 255.0, 240.0 / 255.0, 245.0 / 255.0];
        let bot = [
            base_bot[0] + (hr - base_bot[0]) * 0.26,
            base_bot[1] + (hg - base_bot[1]) * 0.26,
            base_bot[2] + (hb - base_bot[2]) * 0.26,
        ];
        (top, bot)
    } else {
        // Achromatic neutral gradient `#FFFFFF -> #E6E7EC`.
        (
            [1.0, 1.0, 1.0],
            [230.0 / 255.0, 231.0 / 255.0, 236.0 / 255.0],
        )
    };

    let size_f = size as f32;
    let radius = size_f * 0.44;
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.488;
    let shadow_cy = cy + size_f * 0.020;
    let shadow_blur = (size_f * 0.035).max(1.5);
    let tile_top = cy - radius;

    // Glyph placement rectangle (for irregular icons: centered inside tile at 76% scale).
    let glyph_max = tile_diam * 0.76;
    let glyph_scale = glyph_max / bw.max(bh);
    let glyph_w = bw * glyph_scale;
    let glyph_h = bh * glyph_scale;
    let glyph_left = cx - glyph_w * 0.5;
    let glyph_top = cy - glyph_h * 0.5;

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
            let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);

            // Subtle unified drop shadow beneath the squircle, strictly zero on outer 1px canvas edge.
            let shadow_a = if x == 0 || y == 0 || x + 1 == size || y + 1 == size {
                0.0
            } else {
                let sd_sh = squircle_signed_dist_px(px, py, cx, shadow_cy, radius);
                if sd_sh >= shadow_blur {
                    0.0
                } else if sd_sh <= 0.0 {
                    0.20
                } else {
                    let t = 1.0 - (sd_sh / shadow_blur);
                    0.20 * t * t
                }
            };

            if cov <= 0.0 && shadow_a <= 0.0 {
                continue;
            }

            let (mut rgb_pm, mut tile_a) = if cov > 0.0 {
                if is_full_bleed_square {
                    let u = ((px - (cx - radius)) / tile_diam).clamp(0.0, 1.0);
                    let v = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
                    let sx = min_x as f32 + u * (bw - 1.0).max(0.0);
                    let sy = min_y as f32 + v * (bh - 1.0).max(0.0);
                    let sample = sample_premul_filtered(
                        &src.pixels,
                        src.width,
                        sx,
                        sy,
                        bw / tile_diam,
                        bh / tile_diam,
                        PixelBBox {
                            min_x,
                            min_y,
                            max_x,
                            max_y,
                        },
                    );
                    if already_rounded_plate && cov < 1.0 {
                        if sample[3] > cov && sample[3] > 1e-6 {
                            let s = cov / sample[3];
                            ([sample[0] * s, sample[1] * s, sample[2] * s], cov)
                        } else {
                            ([sample[0], sample[1], sample[2]], sample[3])
                        }
                    } else {
                        (
                            [sample[0] * cov, sample[1] * cov, sample[2] * cov],
                            sample[3] * cov,
                        )
                    }
                } else {
                    // Opaque vertical soft gradient tile.
                    let bg_r = grad_top[0] + (grad_bot[0] - grad_top[0]) * v_norm;
                    let bg_g = grad_top[1] + (grad_bot[1] - grad_top[1]) * v_norm;
                    let bg_b = grad_top[2] + (grad_bot[2] - grad_top[2]) * v_norm;

                    let (mut r, mut g, mut b) = (bg_r, bg_g, bg_b);
                    if px >= glyph_left
                        && px <= glyph_left + glyph_w
                        && py >= glyph_top
                        && py <= glyph_top + glyph_h
                    {
                        let gu = ((px - glyph_left) / glyph_w).clamp(0.0, 1.0);
                        let gv = ((py - glyph_top) / glyph_h).clamp(0.0, 1.0);
                        let sx = min_x as f32 + gu * (bw - 1.0).max(0.0);
                        let sy = min_y as f32 + gv * (bh - 1.0).max(0.0);
                        let sample = sample_premul_filtered(
                            &src.pixels,
                            src.width,
                            sx,
                            sy,
                            bw / glyph_w,
                            bh / glyph_h,
                            PixelBBox {
                                min_x,
                                min_y,
                                max_x,
                                max_y,
                            },
                        );
                        // SrcOver premultiplied glyph over opaque tile background.
                        let inv_a = 1.0 - sample[3];
                        r = sample[0] + bg_r * inv_a;
                        g = sample[1] + bg_g * inv_a;
                        b = sample[2] + bg_b * inv_a;
                    }
                    ([r * cov, g * cov, b * cov], cov)
                }
            } else {
                ([0.0, 0.0, 0.0], 0.0)
            };

            // 1.5px top-lit specular hairline rim along inner squircle perimeter (smoothstep falloff).
            if cov > 0.0 && sd <= 0.5 && sd > -1.5 && tile_a > 0.0 {
                let raw_band = (1.0 - (sd.min(0.0).abs() / 1.5)).clamp(0.0, 1.0);
                let rim_band = raw_band * raw_band * (3.0 - 2.0 * raw_band);
                let rim_strength = if v_norm < 0.35 {
                    0.42 - (v_norm / 0.35) * 0.30
                } else {
                    0.12 - ((v_norm - 0.35) / 0.65) * 0.06
                };
                let rim_a = (rim_band * rim_strength * tile_a).clamp(0.0, 1.0);
                let inv_rim = 1.0 - rim_a;
                rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
                rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
                rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
                tile_a = (rim_a + tile_a * inv_rim).min(1.0);
            }

            // Composite squircle tile over black drop shadow (shadow RGB == 0).
            let final_a = (tile_a + shadow_a * (1.0 - tile_a)).clamp(0.0, 1.0);
            let a_u8 = (final_a * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let r_u8 = (rgb_pm[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
            let g_u8 = (rgb_pm[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
            let b_u8 = (rgb_pm[2] * 255.0).round().clamp(0.0, max_rgb) as u8;

            let idx = row_out + (x as usize) * 4;
            out[idx] = r_u8;
            out[idx + 1] = g_u8;
            out[idx + 2] = b_u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

/// Trims transparent outer margins (`alpha > 8`) from a user-supplied custom icon and scales it
/// centered into an `out_px x out_px` premultiplied RGBA8 canvas preserving exact original aspect
/// ratio — WITHOUT adding any synthetic squircle tile background or mask.
pub fn fit_custom_icon(src: &IconRgba, out_px: u32) -> IconRgba {
    let size = out_px.max(16);
    let expected = (src.width as usize)
        .checked_mul(src.height as usize)
        .and_then(|n| n.checked_mul(4));
    if src.width == 0 || src.height == 0 || expected != Some(src.pixels.len()) {
        return IconRgba {
            width: size,
            height: size,
            pixels: vec![0u8; (size as usize) * (size as usize) * 4],
        };
    }

    let mut min_x = src.width;
    let mut min_y = src.height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    let sw = src.width as usize;
    for y in 0..src.height {
        let row_base = (y as usize) * sw * 4;
        for x in 0..src.width {
            if src.pixels[row_base + (x as usize) * 4 + 3] > 8 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    if !found {
        return IconRgba {
            width: size,
            height: size,
            pixels: vec![0u8; (size as usize) * (size as usize) * 4],
        };
    }

    let bw = (max_x - min_x + 1) as f32;
    let bh = (max_y - min_y + 1) as f32;
    let size_f = size as f32;
    let scale = size_f / bw.max(bh);
    let dst_w = bw * scale;
    let dst_h = bh * scale;
    let dst_left = (size_f - dst_w) * 0.5;
    let dst_top = (size_f - dst_h) * 0.5;

    let step_x = bw / dst_w.max(1.0);
    let step_y = bh / dst_h.max(1.0);
    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];

    for y in 0..size {
        let py = y as f32 + 0.5;
        if py < dst_top || py > dst_top + dst_h {
            continue;
        }
        let v = ((py - dst_top) / dst_h).clamp(0.0, 1.0);
        let sy = min_y as f32 + v * (bh - 1.0).max(0.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            if px < dst_left || px > dst_left + dst_w {
                continue;
            }
            let u = ((px - dst_left) / dst_w).clamp(0.0, 1.0);
            let sx = min_x as f32 + u * (bw - 1.0).max(0.0);
            let sample = sample_premul_filtered(
                &src.pixels,
                src.width,
                sx,
                sy,
                step_x,
                step_y,
                PixelBBox {
                    min_x,
                    min_y,
                    max_x,
                    max_y,
                },
            );
            let a_u8 = (sample[3] * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let idx = row_out + (x as usize) * 4;
            out[idx] = (sample[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 1] = (sample[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 2] = (sample[2] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

/// Loads a user-selected custom icon override at `path`:
/// - Image files (`.png`, `.ico`, `.jpg`, `.jpeg`, `.bmp`) decode via WIC and run
///   [`fit_custom_icon`] (transparent-margin trim + centered aspect-preserving fit, no tile background).
/// - Executable / shortcut / DLL files (`.exe`, `.dll`, `.lnk`, or fallback) run [`extract_icon_from_path`].
pub fn load_custom_icon_from_path(path: &Path, out_px: u32) -> Result<IconRgba> {
    let target_px = out_px.max(16);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if matches!(ext.as_str(), "png" | "ico" | "jpg" | "jpeg" | "bmp") {
        if let Ok(bytes) = std::fs::read(path)
            && let Ok(decoded) = decode_largest_ico_or_image_bytes(&bytes)
        {
            return Ok(fit_custom_icon(&decoded, target_px));
        }
        if ext == "ico" {
            return extract_icon_from_path(path, target_px);
        }
        return Err(ShellWin32Error::InvalidState(format!(
            "failed to decode custom image icon {}",
            path.display()
        )));
    }

    extract_icon_from_path(path, target_px)
}

/// Opens the native Win32 COM `IFileOpenDialog` modal picker filtered to icon & image formats
/// (`*.png;*.ico;*.jpg;*.jpeg;*.bmp;*.exe;*.dll;*.lnk`).
///
/// Always call from a dedicated background STA worker thread so the shell UI loop never blocks
/// while the modal picker is open. Uses `FOS_NOCHANGEDIR` to preserve the process working directory.
pub fn pick_icon_file(owner_hwnd: isize) -> Option<PathBuf> {
    let _com = ComGuard::init_sta();
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;

    let existing_opts = unsafe { dialog.GetOptions() }.ok()?;
    let opts = existing_opts
        | FOS_FORCEFILESYSTEM
        | FOS_FILEMUSTEXIST
        | FOS_PATHMUSTEXIST
        | FOS_NOCHANGEDIR;
    unsafe { dialog.SetOptions(opts) }.ok()?;

    let filters = [
        COMDLG_FILTERSPEC {
            pszName: w!("Icon & Image Files"),
            pszSpec: w!("*.png;*.ico;*.jpg;*.jpeg;*.bmp;*.exe;*.dll;*.lnk"),
        },
        COMDLG_FILTERSPEC {
            pszName: w!("Image Files (*.png;*.ico;*.jpg;*.bmp)"),
            pszSpec: w!("*.png;*.ico;*.jpg;*.jpeg;*.bmp"),
        },
        COMDLG_FILTERSPEC {
            pszName: w!("Executables & Shortcuts (*.exe;*.dll;*.lnk)"),
            pszSpec: w!("*.exe;*.dll;*.lnk"),
        },
    ];
    let _ = unsafe { dialog.SetFileTypes(&filters) };
    let _ = unsafe { dialog.SetFileTypeIndex(1) };

    let _ = unsafe { dialog.SetTitle(w!("Select Custom Icon")) };

    let owner = if owner_hwnd != 0 {
        Some(HWND(owner_hwnd as *mut c_void))
    } else {
        None
    };
    unsafe { dialog.Show(owner) }.ok()?;

    let item = unsafe { dialog.GetResult() }.ok()?;
    let pwstr = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
    let pwstr_guard = OwnedCoTaskMemPwstr::from_raw(pwstr)?;
    let path_str = pwstr_guard.to_string_lossy();
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

/// Offline procedural generator for the Dock Apps Launcher (`rune:apps`) icon at `size_px x size_px`
/// premultiplied RGBA8: renders an `n = 4.0` continuous squircle dark liquid-glass tile with subtle
/// drop shadow (`Alpha == 0` along the outer 1px perimeter), `1.5px` top-lit specular rim, and a
/// centered 3×3 grid of vibrant macOS-palette rounded-square tiles.
pub fn build_apps_launcher_icon(size_px: u32) -> IconRgba {
    let size = size_px.max(16);
    let size_f = size as f32;
    let radius = size_f * 0.44;
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.488;
    let shadow_cy = cy + size_f * 0.020;
    let shadow_blur = (size_f * 0.035).max(1.5);
    let tile_top = cy - radius;

    // 3x3 colorful macOS palette (`row * 3 + col`), linear-like sRGB floats in `0.0..=1.0`.
    const GRID_COLORS: [[f32; 3]; 9] = [
        [1.0, 69.0 / 255.0, 58.0 / 255.0],             // (0,0) Coral Red
        [1.0, 159.0 / 255.0, 10.0 / 255.0],            // (0,1) Vibrant Orange
        [1.0, 214.0 / 255.0, 10.0 / 255.0],            // (0,2) Warm Yellow
        [48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0],   // (1,0) Fresh Green
        [64.0 / 255.0, 200.0 / 255.0, 224.0 / 255.0],  // (1,1) Mint Teal
        [10.0 / 255.0, 132.0 / 255.0, 1.0],            // (1,2) Vivid Blue
        [94.0 / 255.0, 92.0 / 255.0, 230.0 / 255.0],   // (2,0) Indigo
        [191.0 / 255.0, 90.0 / 255.0, 242.0 / 255.0],  // (2,1) Purple
        [1.0, 55.0 / 255.0, 95.0 / 255.0],             // (2,2) Pink
    ];

    let cell_size = tile_diam * 0.195;
    let cell_half = cell_size * 0.5;
    let cell_step = tile_diam * 0.262;
    let bg_top = [52.0 / 255.0, 57.0 / 255.0, 70.0 / 255.0];
    let bg_bot = [28.0 / 255.0, 31.0 / 255.0, 40.0 / 255.0];

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
            let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);

            let shadow_a = if x == 0 || y == 0 || x + 1 == size || y + 1 == size {
                0.0
            } else {
                let sd_sh = squircle_signed_dist_px(px, py, cx, shadow_cy, radius);
                if sd_sh >= shadow_blur {
                    0.0
                } else if sd_sh <= 0.0 {
                    0.22
                } else {
                    let t = 1.0 - (sd_sh / shadow_blur);
                    0.22 * t * t
                }
            };

            if cov <= 0.0 && shadow_a <= 0.0 {
                continue;
            }

            let mut rgb_pm = [0.0f32; 3];
            let mut tile_a = 0.0f32;
            if cov > 0.0 {
                let mut r = bg_top[0] + (bg_bot[0] - bg_top[0]) * v_norm;
                let mut g = bg_top[1] + (bg_bot[1] - bg_top[1]) * v_norm;
                let mut b = bg_top[2] + (bg_bot[2] - bg_top[2]) * v_norm;

                // Evaluate centered 3x3 rounded-square grid cells.
                for gy in 0..3i32 {
                    let cell_cy = cy + (gy - 1) as f32 * cell_step;
                    if (py - cell_cy).abs() > cell_half + 1.5 {
                        continue;
                    }
                    for gx in 0..3i32 {
                        let cell_cx = cx + (gx - 1) as f32 * cell_step;
                        if (px - cell_cx).abs() > cell_half + 1.5 {
                            continue;
                        }
                        let cell_sd = squircle_signed_dist_px(px, py, cell_cx, cell_cy, cell_half);
                        let cell_cov = squircle_pixel_coverage(px, py, cell_cx, cell_cy, cell_half, cell_sd);
                        if cell_cov > 0.0 {
                            let base = GRID_COLORS[(gy * 3 + gx) as usize];
                            // Subtle top-lit sheen across each small tile.
                            let cell_v = ((py - (cell_cy - cell_half)) / cell_size).clamp(0.0, 1.0);
                            let sheen = (1.0 - cell_v) * 0.16;
                            let cr = (base[0] + (1.0 - base[0]) * sheen).clamp(0.0, 1.0);
                            let cg = (base[1] + (1.0 - base[1]) * sheen).clamp(0.0, 1.0);
                            let cb = (base[2] + (1.0 - base[2]) * sheen).clamp(0.0, 1.0);
                            let inv = 1.0 - cell_cov;
                            r = cr * cell_cov + r * inv;
                            g = cg * cell_cov + g * inv;
                            b = cb * cell_cov + b * inv;
                        }
                    }
                }

                rgb_pm = [r * cov, g * cov, b * cov];
                tile_a = cov;

                // 1.5px top-lit specular hairline rim matching squircle Dock icon tiles.
                if sd <= 0.5 && sd > -1.5 {
                    let rim_band = (1.0 - (sd.min(0.0).abs() / 1.5)).clamp(0.0, 1.0);
                    let rim_strength = if v_norm < 0.35 {
                        0.40 - (v_norm / 0.35) * 0.28
                    } else {
                        0.12 - ((v_norm - 0.35) / 0.65) * 0.06
                    };
                    let rim_a = (rim_band * rim_strength * tile_a).clamp(0.0, 1.0);
                    let inv_rim = 1.0 - rim_a;
                    rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
                    rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
                    rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
                    tile_a = (rim_a + tile_a * inv_rim).min(1.0);
                }
            }

            let final_a = (tile_a + shadow_a * (1.0 - tile_a)).clamp(0.0, 1.0);
            let a_u8 = (final_a * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let idx = row_out + (x as usize) * 4;
            out[idx] = (rgb_pm[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 1] = (rgb_pm[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 2] = (rgb_pm[2] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

/// Offline procedural generator for the built-in macOS-style generic app placeholder icon
/// (`n = 4.0` continuous squircle frosted slate tile with centered soft app glyph, subtle drop
/// shadow with `Alpha == 0` along the outer 1px edge, and `1.5px` top-lit specular rim).
///
/// Used on Dock Frame 0 when an application icon misses the binary disk cache so Frame 0 renders
/// instantaneously (`< 0.1 ms` via [`default_placeholder_app_icon_straight`]) with zero COM/GDI.
pub fn build_default_placeholder_icon(size_px: u32) -> IconRgba {
    let size = size_px.max(16);
    let size_f = size as f32;
    let radius = size_f * 0.44;
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.488;
    let shadow_cy = cy + size_f * 0.020;
    let shadow_blur = (size_f * 0.035).max(1.5);
    let tile_top = cy - radius;

    // Neutral macOS frosted glass-slate gradient (`#5B6478` -> `#363D4D`).
    let bg_top = [91.0 / 255.0, 100.0 / 255.0, 120.0 / 255.0];
    let bg_bot = [54.0 / 255.0, 61.0 / 255.0, 77.0 / 255.0];

    // Centered subtle rounded-window emblem inside the tile.
    let emblem_r = tile_diam * 0.23;
    let emblem_bar_y = cy - emblem_r * 0.42;

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
            let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);

            let shadow_a = if x == 0 || y == 0 || x + 1 == size || y + 1 == size {
                0.0
            } else {
                let sd_sh = squircle_signed_dist_px(px, py, cx, shadow_cy, radius);
                if sd_sh >= shadow_blur {
                    0.0
                } else if sd_sh <= 0.0 {
                    0.20
                } else {
                    let t = 1.0 - (sd_sh / shadow_blur);
                    0.20 * t * t
                }
            };

            if cov <= 0.0 && shadow_a <= 0.0 {
                continue;
            }

            let mut rgb_pm = [0.0f32; 3];
            let mut tile_a = 0.0f32;
            if cov > 0.0 {
                let mut r = bg_top[0] + (bg_bot[0] - bg_top[0]) * v_norm;
                let mut g = bg_top[1] + (bg_bot[1] - bg_top[1]) * v_norm;
                let mut b = bg_top[2] + (bg_bot[2] - bg_top[2]) * v_norm;

                // Subtle centered frosted squircle window emblem.
                let em_sd = squircle_signed_dist_px(px, py, cx, cy, emblem_r);
                let em_cov = squircle_pixel_coverage(px, py, cx, cy, emblem_r, em_sd);
                if em_cov > 0.0 {
                    let is_header = py < emblem_bar_y;
                    let fg_a = if is_header { 0.34 } else { 0.22 } * em_cov;
                    let inv = 1.0 - fg_a;
                    r = 0.94 * fg_a + r * inv;
                    g = 0.96 * fg_a + g * inv;
                    b = 1.00 * fg_a + b * inv;
                }

                rgb_pm = [r * cov, g * cov, b * cov];
                tile_a = cov;

                // 1.5px top-lit specular hairline rim matching macOS Dock icon tiles.
                if sd <= 0.5 && sd > -1.5 {
                    let raw_band = (1.0 - (sd.min(0.0).abs() / 1.5)).clamp(0.0, 1.0);
                    let rim_band = raw_band * raw_band * (3.0 - 2.0 * raw_band);
                    let rim_strength = if v_norm < 0.35 {
                        0.40 - (v_norm / 0.35) * 0.28
                    } else {
                        0.12 - ((v_norm - 0.35) / 0.65) * 0.06
                    };
                    let rim_a = (rim_band * rim_strength * tile_a).clamp(0.0, 1.0);
                    let inv_rim = 1.0 - rim_a;
                    rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
                    rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
                    rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
                    tile_a = (rim_a + tile_a * inv_rim).min(1.0);
                }
            }

            let final_a = (tile_a + shadow_a * (1.0 - tile_a)).clamp(0.0, 1.0);
            let a_u8 = (final_a * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let idx = row_out + (x as usize) * 4;
            out[idx] = (rgb_pm[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 1] = (rgb_pm[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 2] = (rgb_pm[2] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

/// Offline procedural Frame-0 placeholder icon for the Downloads Stack folder tile (macOS sky-blue
/// squircle gradient with subtle folder tab crease, zero COM/Shell I/O).
pub fn build_default_placeholder_folder_icon(size_px: u32) -> IconRgba {
    let size = size_px.max(16);
    let size_f = size as f32;
    let radius = size_f * 0.44;
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.488;
    let shadow_cy = cy + size_f * 0.020;
    let shadow_blur = (size_f * 0.035).max(1.5);
    let tile_top = cy - radius;

    let bg_top = [104.0 / 255.0, 200.0 / 255.0, 252.0 / 255.0];
    let bg_bot = [18.0 / 255.0, 132.0 / 255.0, 240.0 / 255.0];
    let crease_y = tile_top + tile_diam * 0.28;

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;
        for x in 0..size {
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
            let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);

            let shadow_a = if x == 0 || y == 0 || x + 1 == size || y + 1 == size {
                0.0
            } else {
                let sd_sh = squircle_signed_dist_px(px, py, cx, shadow_cy, radius);
                if sd_sh >= shadow_blur {
                    0.0
                } else if sd_sh <= 0.0 {
                    0.20
                } else {
                    let t = 1.0 - (sd_sh / shadow_blur);
                    0.20 * t * t
                }
            };

            if cov <= 0.0 && shadow_a <= 0.0 {
                continue;
            }

            let mut rgb_pm = [0.0f32; 3];
            let mut tile_a = 0.0f32;
            if cov > 0.0 {
                let mut r = bg_top[0] + (bg_bot[0] - bg_top[0]) * v_norm;
                let mut g = bg_top[1] + (bg_bot[1] - bg_top[1]) * v_norm;
                let mut b = bg_top[2] + (bg_bot[2] - bg_top[2]) * v_norm;
                if py < crease_y {
                    r *= 0.88;
                    g *= 0.90;
                    b *= 0.94;
                }
                rgb_pm = [r * cov, g * cov, b * cov];
                tile_a = cov;
                if sd <= 0.5 && sd > -1.5 {
                    let raw_band = (1.0 - (sd.min(0.0).abs() / 1.5)).clamp(0.0, 1.0);
                    let rim_band = raw_band * raw_band * (3.0 - 2.0 * raw_band);
                    let rim_a = (rim_band * 0.32 * tile_a).clamp(0.0, 1.0);
                    let inv_rim = 1.0 - rim_a;
                    rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
                    rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
                    rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
                    tile_a = (rim_a + tile_a * inv_rim).min(1.0);
                }
            }

            let final_a = (tile_a + shadow_a * (1.0 - tile_a)).clamp(0.0, 1.0);
            let a_u8 = (final_a * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let idx = row_out + (x as usize) * 4;
            out[idx] = (rgb_pm[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 1] = (rgb_pm[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 2] = (rgb_pm[2] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

/// Returns the cached `128x128` premultiplied default placeholder app [`IconRgba`] (computed once).
pub fn default_placeholder_app_icon() -> &'static IconRgba {
    static ICON: OnceLock<IconRgba> = OnceLock::new();
    ICON.get_or_init(|| build_default_placeholder_icon(DEFAULT_PLACEHOLDER_ICON_SIZE))
}

/// Returns the cached `128x128` straight-alpha default placeholder app [`StraightIconRgba`] for
/// instant Frame-0 Dock rendering on cache miss (zero COM/GDI/allocation on repeated reads).
pub fn default_placeholder_app_icon_straight() -> &'static StraightIconRgba {
    static ICON: OnceLock<StraightIconRgba> = OnceLock::new();
    ICON.get_or_init(|| StraightIconRgba::from_premultiplied(default_placeholder_app_icon()))
}

/// Returns a cached `128x128` straight-alpha placeholder [`StraightIconRgba`] for the Dock Trash
/// slot on cold Frame 0 before the STA worker extracts the stock Windows Recycle Bin icon.
pub fn default_placeholder_recycle_bin_icon_straight() -> &'static StraightIconRgba {
    static ICON: OnceLock<StraightIconRgba> = OnceLock::new();
    ICON.get_or_init(|| StraightIconRgba::from_premultiplied(default_placeholder_app_icon()))
}

/// Returns a cached `128x128` straight-alpha placeholder [`StraightIconRgba`] for the Downloads
/// Stack folder slot on cold Frame 0 before the STA worker extracts the native folder icon.
pub fn default_placeholder_folder_icon_straight() -> &'static StraightIconRgba {
    static ICON: OnceLock<StraightIconRgba> = OnceLock::new();
    ICON.get_or_init(|| {
        let pm = build_default_placeholder_folder_icon(DEFAULT_PLACEHOLDER_ICON_SIZE);
        StraightIconRgba::from_premultiplied(&pm)
    })
}

/// Thread-safe cache of premultiplied RGBA8 icons keyed by `app_id`.
#[derive(Clone)]
pub struct IconCache {
    icon_size: u32,
    entries: Arc<RwLock<HashMap<String, Arc<IconRgba>>>>,
}

impl Default for IconCache {
    fn default() -> Self {
        Self::new(DEFAULT_ICON_SIZE)
    }
}

impl IconCache {
    /// Creates an empty icon cache targeting `icon_size x icon_size` (default `256`).
    pub fn new(icon_size: u32) -> Self {
        Self {
            icon_size: icon_size.max(16),
            entries: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Returns the configured icon extraction resolution in pixels.
    pub fn icon_size(&self) -> u32 {
        self.icon_size
    }

    /// Looks up a cached icon by `app_id`.
    pub fn get(&self, app_id: &str) -> Option<Arc<IconRgba>> {
        self.entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(app_id)
            .cloned()
    }

    /// Returns the cached icon for `entry.app_id`, or extracts and caches it on miss.
    pub fn get_or_extract(&self, entry: &DockAppEntry) -> Option<Arc<IconRgba>> {
        if let Some(cached) = self.get(&entry.app_id) {
            return Some(cached);
        }
        let extracted = extract_icon_for_app(entry, self.icon_size).ok()?;
        Some(self.insert(entry.app_id.clone(), extracted))
    }

    /// Inserts or replaces an icon in the cache.
    pub fn insert(&self, app_id: impl Into<String>, icon: IconRgba) -> Arc<IconRgba> {
        let arc = Arc::new(icon);
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(app_id.into(), Arc::clone(&arc));
        arc
    }

    /// Removes a single entry from the cache.
    pub fn invalidate(&self, app_id: &str) {
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(app_id);
    }

    /// Clears all cached icons.
    pub fn clear(&self) {
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Returns the number of cached icons.
    pub fn len(&self) -> usize {
        self.entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Returns `true` if the cache contains no icons.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn bgra_to_premultiplied_rgba_premultiplies_and_swizzles() {
        // Pixel 0: BGRA(200, 100, 50, 255) -> RGBA(50, 100, 200, 255)
        // Pixel 1: BGRA(255, 128, 0, 128)  -> RGBA(0, 64, 128, 128)
        // Pixel 2: BGRA(255, 255, 255, 0)  -> RGBA(0, 0, 0, 0)
        let bgra = [
            200, 100, 50, 255, //
            255, 128, 0, 128, //
            255, 255, 255, 0,
        ];
        let rgba = bgra_to_premultiplied_rgba(&bgra, None);
        assert_eq!(
            rgba,
            vec![
                50, 100, 200, 255, //
                0, 64, 128, 128, //
                0, 0, 0, 0,
            ]
        );
    }

    #[test]
    fn bgra_legacy_all_zero_alpha_with_mask_restores_transparency() {
        // Two pixels with alpha == 0; first has black mask (opaque), second white mask (transparent).
        let bgra = [
            10, 20, 30, 0, //
            40, 50, 60, 0,
        ];
        let mask = [
            0, 0, 0, 0, // opaque
            255, 255, 255, 0, // transparent
        ];
        let rgba = bgra_to_premultiplied_rgba(&bgra, Some(&mask));
        assert_eq!(rgba, vec![30, 20, 10, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn bgra_legacy_all_zero_alpha_without_mask_promotes_nonblack() {
        let bgra = [
            0, 0, 0, 0, // stays transparent
            10, 20, 30, 0, // promoted to opaque
        ];
        let rgba = bgra_to_premultiplied_rgba(&bgra, None);
        assert_eq!(rgba, vec![0, 0, 0, 0, 30, 20, 10, 255]);
    }

    #[test]
    fn extract_256px_icon_from_system_exe_and_cache() {
        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let notepad = PathBuf::from(r"C:\Windows\System32\notepad.exe");
        if !notepad.exists() {
            return;
        }
        let icon = extract_icon_from_path(&notepad, DEFAULT_ICON_SIZE)
            .expect("notepad.exe icon extraction should succeed");
        assert!(icon.width >= 32 && icon.height >= 32);
        assert_eq!(
            icon.width, icon.height,
            "extracted icon must always be normalized to a square 1:1 canvas"
        );
        assert_eq!(icon.pixels.len(), (icon.width * icon.height * 4) as usize);
        // Verify valid premultiplied alpha invariant on every pixel (r,g,b <= a)
        for &[r, g, b, a] in icon.pixels.as_chunks::<4>().0 {
            assert!(r <= a && g <= a && b <= a);
        }

        let cache = IconCache::default();
        assert!(cache.is_empty());
        let entry = DockAppEntry {
            app_id: "test-notepad".into(),
            title: "Notepad".into(),
            exe_path: Some(notepad),
            launch_path: None,
            hwnds: vec![],
            windows: vec![],
            is_pinned: false,
            is_running: false,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 0,
        };
        let first = cache.get_or_extract(&entry).expect("cache should extract");
        let second = cache.get("test-notepad").expect("cache should hit");
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn to_straight_rgba_unpremultiplies_cleanly() {
        let icon = IconRgba {
            width: 3,
            height: 1,
            pixels: vec![
                50, 100, 200, 255, // opaque
                0, 64, 128, 128, // ~50% alpha
                0, 0, 0, 0, // transparent
            ],
        };
        let straight = icon.to_straight_rgba();
        assert_eq!(&straight[0..4], &[50, 100, 200, 255]);
        assert_eq!(straight[4], 0);
        assert!((straight[5] as i16 - 128).abs() <= 1);
        assert!((straight[6] as i16 - 255).abs() <= 1);
        assert_eq!(straight[7], 128);
        assert_eq!(&straight[8..12], &[0, 0, 0, 0]);
    }

    fn pixel_at(icon: &IconRgba, x: u32, y: u32) -> [u8; 4] {
        let idx = ((y as usize) * (icon.width as usize) + (x as usize)) * 4;
        [
            icon.pixels[idx],
            icon.pixels[idx + 1],
            icon.pixels[idx + 2],
            icon.pixels[idx + 3],
        ]
    }

    #[test]
    fn pad_rgba_to_square_centers_tall_128x256_icon_at_exact_aspect_ratio() {
        // Simulate a tall 128x256 icon (e.g. narrow Recycle Bin bitmap) with distinct encoded pixels.
        let (w, h) = (128u32, 256u32);
        let mut src = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                // Valid premultiplied RGBA8 (alpha = 255).
                src[idx] = (x as u8).wrapping_mul(2);
                src[idx + 1] = y as u8;
                src[idx + 2] = 180;
                src[idx + 3] = 255;
            }
        }

        let squared = pad_rgba_to_square(w, h, src.clone());
        assert_eq!(squared.width, 256);
        assert_eq!(squared.height, 256);
        assert_eq!(squared.pixels.len(), 256 * 256 * 4);

        // Centered horizontally: left padding [0..64), content [64..192), right padding [192..256).
        for y in 0..256 {
            for x in 0..64 {
                assert_eq!(pixel_at(&squared, x, y), [0, 0, 0, 0]);
            }
            for x in 192..256 {
                assert_eq!(pixel_at(&squared, x, y), [0, 0, 0, 0]);
            }
            for sx in 0..128 {
                let expected = [(sx as u8).wrapping_mul(2), y as u8, 180, 255];
                assert_eq!(pixel_at(&squared, sx + 64, y), expected);
            }
        }

        // Verify straight-alpha conversion keeps transparent margins pure zero and content crisp.
        let straight = squared.to_straight_rgba();
        assert_eq!(&straight[0..4], &[0, 0, 0, 0]);
        let center_idx = (128 * 256 + 64 + 64) * 4;
        assert_eq!(&straight[center_idx..center_idx + 4], &[128, 128, 180, 255]);
    }

    #[test]
    fn pad_rgba_to_square_centers_wide_256x128_icon_at_exact_aspect_ratio() {
        // Simulate a wide 256x128 banner/terminal-like icon.
        let (w, h) = (256u32, 128u32);
        let mut src = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                src[idx] = x as u8;
                src[idx + 1] = (y as u8).wrapping_mul(2);
                src[idx + 2] = 90;
                src[idx + 3] = 255;
            }
        }

        let squared = IconRgba {
            width: w,
            height: h,
            pixels: src,
        }
        .pad_to_square();
        assert_eq!(squared.width, 256);
        assert_eq!(squared.height, 256);

        // Centered vertically: top padding [0..64), content [64..192), bottom padding [192..256).
        for x in 0..256 {
            for y in 0..64 {
                assert_eq!(pixel_at(&squared, x, y), [0, 0, 0, 0]);
            }
            for y in 192..256 {
                assert_eq!(pixel_at(&squared, x, y), [0, 0, 0, 0]);
            }
            for sy in 0..128 {
                let expected = [x as u8, (sy as u8).wrapping_mul(2), 90, 255];
                assert_eq!(pixel_at(&squared, x, sy + 64), expected);
            }
        }
    }

    #[test]
    fn pad_rgba_to_square_handles_odd_dimensions_and_square_passthrough() {
        let odd_src = vec![255u8; 3 * 5 * 4];
        let odd_sq = pad_rgba_to_square(3, 5, odd_src);
        assert_eq!((odd_sq.width, odd_sq.height), (5, 5));
        // offset_x = (5 - 3) / 2 = 1 -> opaque columns are x = 1, 2, 3; transparent x = 0, 4.
        for y in 0..5 {
            assert_eq!(pixel_at(&odd_sq, 0, y), [0, 0, 0, 0]);
            assert_eq!(pixel_at(&odd_sq, 1, y), [255, 255, 255, 255]);
            assert_eq!(pixel_at(&odd_sq, 3, y), [255, 255, 255, 255]);
            assert_eq!(pixel_at(&odd_sq, 4, y), [0, 0, 0, 0]);
        }

        let sq_src = vec![42u8; 16 * 16 * 4];
        let sq = pad_rgba_to_square(16, 16, sq_src.clone());
        assert_eq!((sq.width, sq.height), (16, 16));
        assert_eq!(sq.pixels, sq_src);
    }

    #[test]
    fn normalize_icon_to_square_rescues_top_left_legacy_icon_without_stretching() {
        // Simulate a Windows SHIL_JUMBO 256x256 canvas containing a tall 24x48 legacy orange icon
        // stuck in the top-left corner (0..24, 0..48). Branch B must crop out the empty 200px+
        // border, Lanczos3-upscale preserving the 1:2 aspect ratio to 74x148 (~66% of 224px plate),
        // and center it onto the 224x224 pale silver-mist (#F6F7FA -> #E5E8F0) squircle plate.
        let mut canvas = vec![0u8; 256 * 256 * 4];
        for y in 0..48usize {
            for x in 0..24usize {
                let idx = (y * 256 + x) * 4;
                canvas[idx..idx + 4].copy_from_slice(&[200, 120, 40, 255]);
            }
        }

        let normalized = normalize_icon_to_square(256, 256, canvas);
        assert_eq!((normalized.width, normalized.height), (256, 256));
        for &[r, g, b, a] in normalized.pixels.as_chunks::<4>().0 {
            assert!(r <= a && g <= a && b <= a);
        }

        // Top-left old stamp corner (0..16, 0..16) must be completely transparent now.
        assert_eq!(pixel_at(&normalized, 4, 4)[3], 0);
        assert_eq!(pixel_at(&normalized, 12, 12)[3], 0);

        // Measure the centered orange glyph bounding box (distinct from neutral silver-mist plate).
        let mut min_x = 256u32;
        let mut max_x = 0u32;
        let mut min_y = 256u32;
        let mut max_y = 0u32;
        for y in 0..256u32 {
            for x in 0..256u32 {
                let [r, g, b, a] = pixel_at(&normalized, x, y);
                if a > 200 && r > 170 && b < 80 && g < 150 {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        let gw = max_x.saturating_sub(min_x) + 1;
        let gh = max_y.saturating_sub(min_y) + 1;
        assert!(
            (140..=152).contains(&gh),
            "tall legacy glyph height should upscale to ~148px (>=140), got {gh}"
        );
        assert!(
            (70..=78).contains(&gw),
            "tall 1:2 legacy glyph width must preserve aspect ratio (~74px, never stretched), got {gw}"
        );
        // Side area on the squircle plate outside the tall glyph must show pale silver-mist gradient.
        let plate_top = pixel_at(&normalized, 48, 36);
        let plate_bot = pixel_at(&normalized, 48, 220);
        assert_eq!(plate_top[3], 255);
        assert_eq!(plate_bot[3], 255);
        assert!(plate_top[0] > plate_bot[0] + 8, "plate must grade #F6F7FA -> #E5E8F0");
    }

    #[test]
    fn normalize_icon_to_square_preserves_centered_recycle_bin_optical_margin() {
        // Normal 256x256 Recycle Bin icon whose wastebasket occupies centered [44..212) x [16..240)
        // must keep its 256x256 optical canvas untouched without distorting or over-cropping!
        let mut canvas = vec![0u8; 256 * 256 * 4];
        for y in 16..240usize {
            for x in 44..212usize {
                let idx = (y * 256 + x) * 4;
                canvas[idx..idx + 4].copy_from_slice(&[180, 190, 200, 255]);
            }
        }

        let normalized = normalize_icon_to_square(256, 256, canvas);
        assert_eq!((normalized.width, normalized.height), (256, 256));
        assert_eq!(pixel_at(&normalized, 43, 128), [0, 0, 0, 0]);
        assert_eq!(pixel_at(&normalized, 44, 128), [180, 190, 200, 255]);
        assert_eq!(pixel_at(&normalized, 211, 128), [180, 190, 200, 255]);
        assert_eq!(pixel_at(&normalized, 212, 128), [0, 0, 0, 0]);
    }

    #[test]
    fn dual_bg_alpha_recovers_opaque_black_translucent_and_transparent_pixels() {
        // Pixel 0: opaque black glyph -> (0,0,0) on black, (0,0,0) on white => alpha=255
        // Pixel 1: opaque red          -> (0,0,220) on black, (0,0,220) on white => alpha=255
        // Pixel 2: ~50% sky blue       -> (128,64,0) on black, (255,191,127) on white => diff=127 => alpha=128
        // Pixel 3: transparent         -> (0,0,0) on black, (255,255,255) on white => diff=255 => alpha=0
        let black = [
            0, 0, 0, 0, //
            0, 0, 220, 0, //
            128, 64, 0, 0, //
            0, 0, 0, 0,
        ];
        let white = [
            0, 0, 0, 255, //
            0, 0, 220, 255, //
            255, 191, 127, 255, //
            255, 255, 255, 255,
        ];
        let rgba = decode_dual_bg_premultiplied_rgba(&black, &white);
        assert_eq!(
            rgba,
            vec![
                0, 0, 0, 255, //
                220, 0, 0, 255, //
                0, 64, 128, 128, //
                0, 0, 0, 0,
            ]
        );
    }

    #[test]
    fn parse_app_exec_link_buffer_decodes_three_utf16_strings() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&0x8000_001Bu32.to_le_bytes()); // ReparseTag
        let payload_len_pos = buf.len();
        buf.extend_from_slice(&0u16.to_le_bytes()); // ReparseDataLength
        buf.extend_from_slice(&0u16.to_le_bytes()); // Reserved
        buf.extend_from_slice(&3u32.to_le_bytes()); // Version = 3
        for s in [
            "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
            "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
            r"C:\Program Files\WindowsApps\WT\WindowsTerminal.exe",
        ] {
            for u in s.encode_utf16().chain(std::iter::once(0)) {
                buf.extend_from_slice(&u.to_le_bytes());
            }
        }
        let data_len = (buf.len() - 8) as u16;
        buf[payload_len_pos..payload_len_pos + 2].copy_from_slice(&data_len.to_le_bytes());

        let parsed = parse_app_exec_link_buffer(&buf).expect("AppExecLink should parse");
        assert_eq!(
            parsed.package_family,
            "Microsoft.WindowsTerminal_8wekyb3d8bbwe"
        );
        assert_eq!(parsed.aumid, "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App");
        assert_eq!(
            parsed.exe_path,
            PathBuf::from(r"C:\Program Files\WindowsApps\WT\WindowsTerminal.exe")
        );
    }

    #[test]
    fn mrt_logo_candidate_prefers_altform_unplated_highest_targetsize() {
        let dir = std::env::temp_dir().join(format!("rune-mrt-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp mrt dir");
        for name in [
            "AppList.png",
            "AppList.targetsize-48_contrast-black.png",
            "AppList.targetsize-96_altform-lightunplated.png",
            "AppList.targetsize-32_altform-unplated.png",
            "AppList.targetsize-256_altform-unplated.png",
        ] {
            std::fs::write(dir.join(name), b"png").expect("write dummy mrt file");
        }
        let picked =
            select_best_mrt_logo_candidate(&dir.join("AppList.png")).expect("should pick asset");
        assert_eq!(
            picked.file_name().and_then(|n| n.to_str()),
            Some("AppList.targetsize-256_altform-unplated.png")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_squircle_tile_clips_full_bleed_square_and_preserves_premul_invariants() {
        // Solid crimson 128x128 full-bleed square (`aspect_diff == 0.0`, `fill == 1.0`).
        let mut pixels = vec![0u8; 128 * 128 * 4];
        for px in pixels.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[210, 30, 45, 255]);
        }
        let src = IconRgba {
            width: 128,
            height: 128,
            pixels,
        };
        let tiled = apply_squircle_tile(&src, 128);
        assert_eq!((tiled.width, tiled.height), (128, 128));
        assert_eq!(tiled.pixels.len(), 128 * 128 * 4);

        // Premultiplied alpha invariant holds for every pixel.
        for &[r, g, b, a] in tiled.pixels.as_chunks::<4>().0 {
            assert!(r <= a && g <= a && b <= a);
        }

        // All 4 outer canvas corners must remain fully transparent (continuous squircle cut + shadow margin).
        for (x, y) in [(0, 0), (127, 0), (0, 127), (127, 127)] {
            assert_eq!(pixel_at(&tiled, x, y)[3], 0, "corner ({x},{y}) must be Alpha==0");
        }

        // Center pixel keeps crimson fill (not replaced by white/gradient tile).
        let center = pixel_at(&tiled, 64, 62);
        assert_eq!(center[3], 255);
        assert!(center[0] >= 200 && center[1] <= 40 && center[2] <= 55);

        // Top specular rim along the squircle top edge (`y = 6` AA rim crest, `y = 7` opaque inner
        // edge of 1.5px rim) is visibly brighter than interior crimson, while deeper interior
        // (`y = 10`) stays unaffected by the 1.5px rim.
        let top_rim_crest = pixel_at(&tiled, 64, 6);
        let top_rim_inner = pixel_at(&tiled, 64, 7);
        let below_rim = pixel_at(&tiled, 64, 10);
        assert!(top_rim_crest[3] >= 200);
        assert_eq!(top_rim_inner[3], 255);
        assert!(
            top_rim_crest[1] > center[1] + 20 && top_rim_inner[1] > center[1],
            "top 1.5px specular rim should lift green/blue over crimson (crest={top_rim_crest:?}, inner={top_rim_inner:?}, center={center:?})"
        );
        assert_eq!(below_rim, center, "1.5px rim must not bleed into interior");
    }

    #[test]
    fn apply_squircle_tile_synthesizes_dominant_hue_gradient_for_chromatic_irregular_glyph() {
        // Irregular bright-blue thin vertical cross inside 128x128 transparent canvas (fill < 0.40).
        let mut pixels = vec![0u8; 128 * 128 * 4];
        for y in 16..112usize {
            for x in 54..74usize {
                let idx = (y * 128 + x) * 4;
                pixels[idx..idx + 4].copy_from_slice(&[20, 90, 240, 255]);
            }
        }
        for y in 54..74usize {
            for x in 16..112usize {
                let idx = (y * 128 + x) * 4;
                pixels[idx..idx + 4].copy_from_slice(&[20, 90, 240, 255]);
            }
        }
        let src = IconRgba {
            width: 128,
            height: 128,
            pixels,
        };
        let tiled = apply_squircle_tile(&src, 128);
        assert_eq!((tiled.width, tiled.height), (128, 128));
        for &[r, g, b, a] in tiled.pixels.as_chunks::<4>().0 {
            assert!(r <= a && g <= a && b <= a);
        }

        // Outer corners transparent.
        assert_eq!(pixel_at(&tiled, 0, 0)[3], 0);
        assert_eq!(pixel_at(&tiled, 127, 127)[3], 0);

        // Background area inside the squircle away from the cross arms (e.g. top-left & bottom-left
        // interior of tile) must be opaque with blue-dominant soft gradient (bottom more tinted than top).
        let bg_top = pixel_at(&tiled, 30, 24);
        let bg_bot = pixel_at(&tiled, 30, 102);
        assert_eq!(bg_top[3], 255);
        assert_eq!(bg_bot[3], 255);
        assert!(
            bg_bot[2] > bg_bot[0] + 15,
            "chromatic blue glyph must tint tile background blue (got {bg_bot:?})"
        );
        assert!(
            (bg_bot[2] as i32 - bg_bot[0] as i32) > (bg_top[2] as i32 - bg_top[0] as i32),
            "bottom tint (26%) must be stronger than top tint (10%): top={bg_top:?}, bot={bg_bot:?}"
        );

        // Center pixel preserves the vibrant blue glyph composited at 76% scale.
        let center = pixel_at(&tiled, 64, 62);
        assert_eq!(center[3], 255);
        assert!(center[2] >= 220 && center[0] <= 40);
    }

    #[test]
    fn apply_squircle_tile_uses_neutral_gradient_for_achromatic_irregular_glyph() {
        // Pure monochrome dark-gray cross (saturation == 0) -> falls back to `#FFFFFF -> #E6E7EC`.
        let mut pixels = vec![0u8; 128 * 128 * 4];
        for y in 16..112usize {
            for x in 56..72usize {
                let idx = (y * 128 + x) * 4;
                pixels[idx..idx + 4].copy_from_slice(&[40, 40, 40, 255]);
            }
        }
        for y in 56..72usize {
            for x in 16..112usize {
                let idx = (y * 128 + x) * 4;
                pixels[idx..idx + 4].copy_from_slice(&[40, 40, 40, 255]);
            }
        }
        let src = IconRgba {
            width: 128,
            height: 128,
            pixels,
        };
        let tiled = apply_squircle_tile(&src, 128);
        assert_eq!((tiled.width, tiled.height), (128, 128));

        let bg_top = pixel_at(&tiled, 30, 24);
        let bg_bot = pixel_at(&tiled, 30, 102);
        assert_eq!(bg_top[3], 255);
        assert_eq!(bg_bot[3], 255);
        // Near-neutral gray-white (`#FFFFFF -> #E6E7EC`) with top brighter than bottom.
        assert!((bg_top[0] as i16 - bg_top[1] as i16).abs() <= 4);
        assert!((bg_bot[0] as i16 - bg_bot[1] as i16).abs() <= 4);
        assert!(
            bg_top[0] > bg_bot[0] + 8,
            "neutral tile should grade top (#FFFFFF) brighter than bottom (#E6E7EC): top={bg_top:?}, bot={bg_bot:?}"
        );
        assert_eq!(pixel_at(&tiled, 0, 0)[3], 0);
    }

    #[test]
    fn fit_custom_icon_trims_transparent_margins_centers_and_adds_no_tile_background() {
        // Wide 80x40 orange rectangle tucked off-center inside a 160x160 transparent canvas.
        let mut pixels = vec![0u8; 160 * 160 * 4];
        for y in 10..50usize {
            for x in 20..100usize {
                let idx = (y * 160 + x) * 4;
                pixels[idx..idx + 4].copy_from_slice(&[240, 140, 20, 255]);
            }
        }
        let src = IconRgba {
            width: 160,
            height: 160,
            pixels,
        };
        let fitted = fit_custom_icon(&src, 128);
        assert_eq!((fitted.width, fitted.height), (128, 128));
        for &[r, g, b, a] in fitted.pixels.as_chunks::<4>().0 {
            assert!(r <= a && g <= a && b <= a);
        }

        // Aspect 2:1 fitted into 128x128 -> occupies full width x=0..128, centered y=32..96.
        // Top & bottom transparent bands MUST remain pure transparent (no synthetic tile background!).
        assert_eq!(pixel_at(&fitted, 64, 10), [0, 0, 0, 0]);
        assert_eq!(pixel_at(&fitted, 64, 118), [0, 0, 0, 0]);
        // Left/right edges of centered band and center itself contain the orange glyph.
        assert_eq!(pixel_at(&fitted, 2, 64), [240, 140, 20, 255]);
        assert_eq!(pixel_at(&fitted, 64, 64), [240, 140, 20, 255]);
        assert_eq!(pixel_at(&fitted, 125, 64), [240, 140, 20, 255]);

        // Also test WIC PNG roundtrip via `load_custom_icon_from_path`.
        let tmp_dir = std::env::temp_dir().join(format!(
            "rune-mac-shell-custom-icon-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create custom icon tmp dir");
        let png_path = tmp_dir.join("custom.png");
        let png_bytes = crate::tray::encode_rgba_png_wic(
            src.width,
            src.height,
            &src.to_straight_rgba(),
        )
        .expect("encode test custom PNG");
        std::fs::write(&png_path, &png_bytes).expect("write test custom PNG");

        let loaded = load_custom_icon_from_path(&png_path, 64).expect("load custom PNG");
        assert_eq!((loaded.width, loaded.height), (64, 64));
        assert_eq!(pixel_at(&loaded, 32, 4)[3], 0, "custom PNG must not gain tile bg");
        assert_eq!(pixel_at(&loaded, 32, 32)[3], 255);
        assert!(pixel_at(&loaded, 32, 32)[0] >= 230);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn build_apps_launcher_icon_renders_concentric_squircle_and_colorful_3x3_grid() {
        let icon = build_apps_launcher_icon(128);
        assert_eq!((icon.width, icon.height), (128, 128));
        assert_eq!(icon.pixels.len(), 128 * 128 * 4);

        // Premultiplied alpha invariant holds across every pixel.
        for &[r, g, b, a] in icon.pixels.as_chunks::<4>().0 {
            assert!(r <= a && g <= a && b <= a);
        }

        // All 4 outer canvas edges remain strictly transparent (Alpha == 0).
        for i in 0..128 {
            assert_eq!(pixel_at(&icon, i, 0)[3], 0);
            assert_eq!(pixel_at(&icon, i, 127)[3], 0);
            assert_eq!(pixel_at(&icon, 0, i)[3], 0);
            assert_eq!(pixel_at(&icon, 127, i)[3], 0);
        }

        // Sample the 3x3 cell centers (`cx = 64, cy = 62.5, step = 128 * 0.88 * 0.262 ≈ 29.5px`).
        let step = (128.0f32 * 0.88 * 0.262).round() as i32;
        let cx = 64i32;
        let cy = 62i32;
        let red_cell = pixel_at(&icon, (cx - step) as u32, (cy - step) as u32);
        let green_cell = pixel_at(&icon, (cx - step) as u32, cy as u32);
        let teal_center = pixel_at(&icon, cx as u32, cy as u32);
        let blue_cell = pixel_at(&icon, (cx + step) as u32, cy as u32);
        let pink_cell = pixel_at(&icon, (cx + step) as u32, (cy + step) as u32);

        assert_eq!(red_cell[3], 255);
        assert!(red_cell[0] > red_cell[2] + 100, "top-left cell should be red: {red_cell:?}");
        assert_eq!(green_cell[3], 255);
        assert!(green_cell[1] > green_cell[0] + 100, "mid-left cell should be green: {green_cell:?}");
        assert_eq!(teal_center[3], 255);
        assert!(teal_center[1] > 170 && teal_center[2] > 190, "center cell should be teal: {teal_center:?}");
        assert_eq!(blue_cell[3], 255);
        assert!(blue_cell[2] > blue_cell[0] + 150, "mid-right cell should be blue: {blue_cell:?}");
        assert_eq!(pink_cell[3], 255);
        assert!(pink_cell[0] > 200 && pink_cell[2] > 70, "bottom-right cell should be pink: {pink_cell:?}");
    }

    #[test]
    fn normalize_shell_parsing_path_collapses_interior_separators_and_preserves_prefixes() {
        assert_eq!(
            normalize_shell_parsing_path(Path::new(r"C:\Program Files (x86)\bv11\\shortcut.ico")),
            r"C:\Program Files (x86)\bv11\shortcut.ico"
        );
        assert_eq!(
            normalize_shell_parsing_path(Path::new(r"C:\Program Files\AMD\CNext\CNext\\branding_rsx.ico")),
            r"C:\Program Files\AMD\CNext\CNext\branding_rsx.ico"
        );
        assert_eq!(
            normalize_shell_parsing_path(Path::new(r"\\server\share\\apps\\demo.ico")),
            r"\\server\share\apps\demo.ico"
        );
        assert_eq!(
            normalize_shell_parsing_path(Path::new(r"\\?\C:\Apps\\demo.exe")),
            r"\\?\C:\Apps\demo.exe"
        );
        assert_eq!(
            normalize_shell_parsing_path(Path::new(r"shell:AppsFolder\dev.argus.taskmanager")),
            r"shell:AppsFolder\dev.argus.taskmanager"
        );
    }

    #[test]
    fn extract_icon_for_shortcut_handles_double_backslash_and_falls_back_to_launch_path() {
        let notepad_with_double_sep = Path::new(r"C:\Windows\\System32\\notepad.exe");
        let extracted = extract_icon_from_path(notepad_with_double_sep, 64)
            .expect("double-backslash path should normalize cleanly");
        assert_eq!((extracted.width, extracted.height), (64, 64));

        let missing = Path::new(r"C:\__nonexistent_rune_icon__\missing.ico");
        let fallback = extract_icon_for_shortcut(
            Some(missing),
            Some(Path::new(r"C:\Windows\System32\notepad.exe")),
            64,
        )
        .expect("missing icon_path must fall back cleanly to launch_path");
        assert_eq!((fallback.width, fallback.height), (64, 64));
    }

    #[test]
    fn apply_squircle_tile_area_downsamples_high_frequency_glyph_and_supersamples_corners() {
        // 256x256 opaque 1px checkerboard (high-frequency Nyquist stress test).
        let w = 256u32;
        let h = 256u32;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let v = if (x + y) % 2 == 0 { 240u8 } else { 20u8 };
                let idx = ((y * w + x) * 4) as usize;
                pixels[idx] = v;
                pixels[idx + 1] = v;
                pixels[idx + 2] = v;
                pixels[idx + 3] = 255;
            }
        }
        let src = IconRgba {
            width: w,
            height: h,
            pixels,
        };
        let tile = apply_squircle_tile(&src, 128);
        assert_eq!((tile.width, tile.height), (128, 128));

        // Interior samples must average cleanly around mid-grey (~130) with zero checkerboard moire.
        let mut min_luma = 255u8;
        let mut max_luma = 0u8;
        for y in 40..88 {
            for x in 40..88 {
                let idx = ((y * 128 + x) * 4) as usize;
                assert_eq!(tile.pixels[idx + 3], 255);
                let luma = tile.pixels[idx];
                min_luma = min_luma.min(luma);
                max_luma = max_luma.max(luma);
            }
        }
        assert!(
            min_luma >= 105 && max_luma <= 155,
            "expected smooth area-averaged interior in [105, 155], got [{min_luma}, {max_luma}]"
        );

        // Top-left curved corner region must have rich partial-alpha coverage levels from 4x4 AA.
        let mut partial_alphas = std::collections::BTreeSet::new();
        for y in 4..28 {
            for x in 4..28 {
                let a = tile.pixels[((y * 128 + x) * 4) as usize + 3];
                if a > 0 && a < 255 {
                    partial_alphas.insert(a);
                }
            }
        }
        assert!(
            partial_alphas.len() >= 6,
            "expected smooth 4x4 supersampled corner coverage levels, got {:?}",
            partial_alphas
        );
    }

    #[test]
    fn dock_icon_size_256_produces_full_hd_squircle_and_supersampled_launcher_icon() {
        assert_eq!(DOCK_ICON_SIZE, 256);

        let launcher = build_apps_launcher_icon(DOCK_ICON_SIZE);
        assert_eq!((launcher.width, launcher.height), (256, 256));
        assert_eq!(launcher.pixels.len(), 256 * 256 * 4);
        for i in 0..256 {
            assert_eq!(pixel_at(&launcher, i, 0)[3], 0);
            assert_eq!(pixel_at(&launcher, i, 255)[3], 0);
            assert_eq!(pixel_at(&launcher, 0, i)[3], 0);
            assert_eq!(pixel_at(&launcher, 255, i)[3], 0);
        }

        // Top-left curved squircle corner must exhibit smooth 4x4 supersampled partial alphas.
        let mut partial_alphas = std::collections::BTreeSet::new();
        for y in 8..56 {
            for x in 8..56 {
                let a = pixel_at(&launcher, x, y)[3];
                if a > 0 && a < 255 {
                    partial_alphas.insert(a);
                }
            }
        }
        assert!(
            partial_alphas.len() >= 8,
            "expected smooth 4x4 supersampled launcher corner coverage levels, got {:?}",
            partial_alphas
        );

        let tiled = apply_squircle_tile(&launcher, DOCK_ICON_SIZE);
        assert_eq!((tiled.width, tiled.height), (256, 256));
        for &[r, g, b, a] in tiled.pixels.as_chunks::<4>().0 {
            assert!(r <= a && g <= a && b <= a);
        }
    }

    #[test]
    fn wm_geticon_timeout_is_strictly_capped_at_40ms() {
        const {
            assert!(WM_GETICON_TIMEOUT_MS > 0 && WM_GETICON_TIMEOUT_MS <= 40);
        }
    }

    #[test]
    fn downscale_2x2_box_rgba_averages_blocks_and_preserves_premul_invariants() {
        // 4x4 checkerboard of [200, 100, 40, 255] and [40, 20, 0, 127].
        // Each 2x2 cell contains two of each -> average = [(200*2+40*2+2)/4 = 120, 60, 20, 191].
        let mut pixels = vec![0u8; 4 * 4 * 4];
        for y in 0..4usize {
            for x in 0..4usize {
                let idx = (y * 4 + x) * 4;
                let px = if (x + y) % 2 == 0 {
                    [200, 100, 40, 255]
                } else {
                    [40, 20, 0, 127]
                };
                pixels[idx..idx + 4].copy_from_slice(&px);
            }
        }
        let half = downscale_2x2_box_rgba(4, 4, &pixels);
        assert_eq!((half.width, half.height), (2, 2));
        for &[r, g, b, a] in half.pixels.as_chunks::<4>().0 {
            assert_eq!([r, g, b, a], [120, 60, 20, 191]);
            assert!(r <= a && g <= a && b <= a);
        }
    }

    #[test]
    fn downscale_icon_rgba_fast_handles_power_of_two_and_non_power_of_two() {
        // 256x256 -> 64x64 uses two pure 2x2 box passes.
        let mut src_256 = vec![0u8; 256 * 256 * 4];
        for (i, px) in src_256.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let v = if i % 2 == 0 { 220u8 } else { 20u8 };
            *px = [v, v / 2, v / 4, 255];
        }
        let out_64 = downscale_icon_rgba_fast(
            IconRgba {
                width: 256,
                height: 256,
                pixels: src_256,
            },
            64,
        );
        assert_eq!((out_64.width, out_64.height), (64, 64));
        for &[r, g, b, a] in out_64.pixels.as_chunks::<4>().0 {
            assert_eq!(a, 255);
            assert!(r <= a && g <= a && b <= a);
            assert!((r as i16 - 120).abs() <= 2);
        }

        // Non-power-of-two 192x96 -> 64x32 (2x2 box to 96x48 then 8.8 fixed bilinear to 64x32).
        let src_rect = vec![80, 120, 160, 200]
            .into_iter()
            .cycle()
            .take(192 * 96 * 4)
            .collect();
        let out_rect = downscale_icon_rgba_fast(
            IconRgba {
                width: 192,
                height: 96,
                pixels: src_rect,
            },
            64,
        );
        assert_eq!((out_rect.width, out_rect.height), (64, 32));
        for &[r, g, b, a] in out_rect.pixels.as_chunks::<4>().0 {
            assert_eq!([r, g, b, a], [80, 120, 160, 200]);
            assert!(r <= a && g <= a && b <= a);
        }
    }

    #[test]
    fn default_placeholder_icons_are_valid_concentric_squircle_tiles() {
        let pm = default_placeholder_app_icon();
        assert_eq!(
            (pm.width, pm.height),
            (DEFAULT_PLACEHOLDER_ICON_SIZE, DEFAULT_PLACEHOLDER_ICON_SIZE)
        );
        assert_eq!(pm.pixels.len(), (pm.width * pm.height * 4) as usize);
        for &[r, g, b, a] in pm.pixels.as_chunks::<4>().0 {
            assert!(r <= a && g <= a && b <= a);
        }
        // Outer 1px border must be strictly transparent (`Alpha == 0`).
        for i in 0..pm.width {
            assert_eq!(pixel_at(pm, i, 0)[3], 0);
            assert_eq!(pixel_at(pm, i, pm.height - 1)[3], 0);
            assert_eq!(pixel_at(pm, 0, i)[3], 0);
            assert_eq!(pixel_at(pm, pm.width - 1, i)[3], 0);
        }
        // Center pixel is opaque slate-glass fill.
        assert_eq!(pixel_at(pm, pm.width / 2, pm.height / 2)[3], 255);

        let straight = default_placeholder_app_icon_straight();
        assert_eq!((straight.width, straight.height), (pm.width, pm.height));
        assert_eq!(straight.pixels.len(), pm.pixels.len());

        let trash = default_placeholder_recycle_bin_icon_straight();
        assert_eq!((trash.width, trash.height), (pm.width, pm.height));

        let folder = default_placeholder_folder_icon_straight();
        assert_eq!((folder.width, folder.height), (pm.width, pm.height));
        // Folder center should be predominantly vibrant blue (b > r + 40).
        let center_idx = ((folder.height / 2) * folder.width + (folder.width / 2)) as usize * 4;
        assert_eq!(folder.pixels[center_idx + 3], 255);
        assert!(folder.pixels[center_idx + 2] > folder.pixels[center_idx] + 40);
    }

    #[test]
    fn straight_icon_rgba_roundtrips_with_premultiplied() {
        let orig = IconRgba {
            width: 2,
            height: 1,
            pixels: vec![
                120, 60, 30, 255, // opaque
                64, 32, 16, 128, // 50% alpha
            ],
        };
        let straight = StraightIconRgba::from_premultiplied(&orig);
        let back = straight.to_premultiplied();
        assert_eq!((back.width, back.height), (2, 1));
        for (&a, &b) in orig.pixels.iter().zip(back.pixels.iter()) {
            assert!((a as i16 - b as i16).abs() <= 1);
        }
    }

    #[test]
    fn normalize_icons_batch_parallel_preserves_order_and_builds_mipmaps() {
        assert!(normalize_icons_batch_parallel(Vec::new()).is_empty());

        let mk_icon = |r: u8, g: u8, b: u8| -> IconRgba {
            let mut pixels = Vec::with_capacity(64 * 64 * 4);
            for _ in 0..(64 * 64) {
                pixels.extend_from_slice(&[r, g, b, 255]);
            }
            IconRgba {
                width: 64,
                height: 64,
                pixels,
            }
        };

        let colors = [(220u8, 40u8, 40u8), (40, 200, 60), (40, 90, 230), (210, 170, 30)];
        let items: Vec<RawIconBatchItem> = colors
            .iter()
            .enumerate()
            .map(|(i, &(r, g, b))| RawIconBatchItem {
                icon: mk_icon(r, g, b),
                target_px: 64,
                apply_squircle: i.is_multiple_of(2),
                build_mipmaps: true,
            })
            .collect();

        let expected: Vec<IconRgba> = items
            .iter()
            .map(|item| {
                let squared = normalize_icon_to_square(
                    item.icon.width,
                    item.icon.height,
                    item.icon.pixels.clone(),
                );
                if item.apply_squircle {
                    apply_squircle_tile(&squared, item.target_px)
                } else if squared.width != item.target_px || squared.height != item.target_px {
                    downscale_icon_rgba_fast(squared, item.target_px)
                } else {
                    squared
                }
            })
            .collect();

        let outputs = normalize_icons_batch_parallel(items);
        assert_eq!(outputs.len(), colors.len());
        for (idx, (out, exp)) in outputs.iter().zip(expected.iter()).enumerate() {
            assert_eq!(out.icon.width, 64, "item {idx} width");
            assert_eq!(out.icon.height, 64, "item {idx} height");
            assert_eq!(out.icon.pixels, exp.pixels, "item {idx} pixels match sequential");
            let dims: Vec<(u32, u32)> = out.mipmaps.iter().map(|m| (m.width, m.height)).collect();
            assert_eq!(
                dims,
                vec![(64, 64), (32, 32), (16, 16), (8, 8), (4, 4), (2, 2), (1, 1)],
                "item {idx} mipmap chain"
            );
        }
    }
}
