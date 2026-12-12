use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory, IWICPalette,
    IWICStream, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_SYSICONINDEX,
    SHGetFileInfoW, SHGetImageList, SHIL_JUMBO, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{HICON, PrivateExtractIconsW};
use windows::core::HSTRING;

use crate::raii::{OwnedHBitmap, OwnedHIcon, OwnedScreenDc};
use crate::{ComGuard, Result, ShellWin32Error};

use super::super::normalize::{
    DEFAULT_ICON_SIZE, IconRgba, NORMALIZE_OPAQUE_ALPHA_THRESHOLD, bgra_to_premultiplied_rgba,
    downscale_icon_rgba_fast, find_opaque_bbox, normalize_icon_to_square,
    read_hbitmap_bgra_with_bpp, shell_item_bgra_to_premultiplied_rgba,
};
use super::hwnd_and_tray::hicon_to_rgba;
use super::path_and_url::normalize_shell_parsing_path;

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
                let raw_w = if bytes[off] == 0 { 256u32 } else { u32::from(bytes[off]) };
                let raw_h = if bytes[off + 1] == 0 { 256u32 } else { u32::from(bytes[off + 1]) };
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
                let payload = &bytes[res_off..end];
                let (w, h) = if payload.starts_with(ICO_PNG_SIGNATURE) && payload.len() >= 24 {
                    let png_w = u32::from_be_bytes([payload[16], payload[17], payload[18], payload[19]]);
                    let png_h = u32::from_be_bytes([payload[20], payload[21], payload[22], payload[23]]);
                    if png_w > 0 && png_h > 0 && png_w <= 2048 && png_h <= 2048 {
                        (png_w.max(raw_w), png_h.max(raw_h))
                    } else {
                        (raw_w, raw_h)
                    }
                } else {
                    (raw_w, raw_h)
                };
                let dim = w.max(h);
                max_any_dim = max_any_dim.max(dim);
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
pub(crate) fn raw_icon_opaque_max_dim(icon: &IconRgba) -> u32 {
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
pub(super) fn icon_has_visible_pixels(icon: &IconRgba) -> bool {
    raw_icon_opaque_max_dim(icon) > 0
}

pub(super) fn decode_direct_image_raw(path: &Path) -> Option<IconRgba> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "ico" | "png" | "jpg" | "jpeg" | "bmp" | "webp") {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let decoded = decode_largest_ico_or_image_bytes(&bytes).ok()?;
    icon_has_visible_pixels(&decoded).then_some(decoded)
}

pub(super) fn try_decode_direct_image_icon(path: &Path, target_px: u32) -> Option<IconRgba> {
    let decoded = decode_direct_image_raw(path)?;
    let squared = normalize_icon_to_square(decoded.width, decoded.height, decoded.pixels);
    Some(downscale_icon_rgba_fast(squared, target_px.max(16)))
}

/// Extracts a raw `HICON` from a PE binary (`.exe`/`.dll`/`.cpl`/`.icl`/`.ico`) at native
/// `256x256` via `PrivateExtractIconsW`, supporting both positive 0-based indices and negative
/// Win32 resource IDs without `SHIL_JUMBO` transparent-margin pollution.
pub(super) fn extract_pe_icon_raw(path: &Path, icon_index: i32, extract_px: u32) -> Option<IconRgba> {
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
pub(super) fn extract_icon_source_raw(
    path: &Path,
    icon_index: i32,
    extract_px: u32,
) -> Option<IconRgba> {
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

/// Extracts the true native `256x256` Jumbo icon (`SHIL_JUMBO = 0x04`) for `normalized` via
/// `SHGetFileInfoW(SHGFI_SYSICONINDEX)` + `SHGetImageList(SHIL_JUMBO)` -> `IImageList::GetIcon`.
/// Never falls back to `SHGFI_LARGEICON` (`32/48px`).
pub(super) fn extract_path_via_shil_jumbo_raw(normalized: &str) -> Option<IconRgba> {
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
            SHGFI_SYSICONINDEX,
        )
    };
    if ok == 0 {
        return None;
    }
    let image_list: IImageList = unsafe { SHGetImageList::<IImageList>(SHIL_JUMBO as i32) }.ok()?;
    let hicon = unsafe { image_list.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0) }.ok()?;
    if hicon.0.is_null() {
        return None;
    }
    let _guard = OwnedHIcon(hicon);
    let raw = hicon_to_rgba(hicon).ok()?;
    icon_has_visible_pixels(&raw).then_some(raw)
}

#[inline]
pub(super) fn pick_higher_res_raw(a: Option<IconRgba>, b: Option<IconRgba>) -> Option<IconRgba> {
    match (a, b) {
        (Some(ia), Some(ib)) => {
            if raw_icon_opaque_max_dim(&ib) > raw_icon_opaque_max_dim(&ia) {
                Some(ib)
            } else {
                Some(ia)
            }
        }
        (Some(ia), None) => Some(ia),
        (None, Some(ib)) => Some(ib),
        (None, None) => None,
    }
}

pub(super) fn extract_pe_or_jumbo_raw(
    path: &Path,
    normalized_hint: Option<&str>,
) -> Option<IconRgba> {
    let pe_raw = path
        .exists()
        .then(|| extract_pe_icon_raw(path, 0, DEFAULT_ICON_SIZE))
        .flatten();
    if pe_raw
        .as_ref()
        .is_some_and(|ic| raw_icon_opaque_max_dim(ic) >= 128)
    {
        return pe_raw;
    }
    let owned_norm;
    let norm = match normalized_hint {
        Some(n) => n,
        None => {
            owned_norm = normalize_shell_parsing_path(path);
            &owned_norm
        }
    };
    let jumbo_raw = extract_path_via_shil_jumbo_raw(norm);
    let mut best = pick_higher_res_raw(pe_raw, jumbo_raw);
    if best
        .as_ref()
        .is_none_or(|ic| raw_icon_opaque_max_dim(ic) < 128)
        && let Ok(si_raw) = extract_icon_from_shell_item_raw(norm, DEFAULT_ICON_SIZE as i32)
        && icon_has_visible_pixels(&si_raw)
    {
        best = pick_higher_res_raw(best, Some(si_raw));
    }
    best
}

pub(super) fn extract_icon_from_shell_item_raw(
    normalized: &str,
    request_size: i32,
) -> Result<IconRgba> {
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
    let (width, height, bpp, bgra) = read_hbitmap_bgra_with_bpp(dc.0, hbitmap)?;
    let pixels = shell_item_bgra_to_premultiplied_rgba(width, height, bpp, &bgra);
    Ok(IconRgba {
        width,
        height,
        pixels,
    })
}

pub(in crate::icons) fn finalize_app_icon(raw: IconRgba, target_px: u32) -> IconRgba {
    let normalized_sq = normalize_icon_to_square(raw.width, raw.height, raw.pixels);
    downscale_icon_rgba_fast(normalized_sq, target_px.max(16))
}
