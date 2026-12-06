//! Win32 WIC image codec for Explorer's `IconSnapshot` `REG_BINARY` blobs: FNV-1a byte hashing,
//! decode of arbitrary WIC-supported bytes (PNG/JPEG/ICO/BMP) into premultiplied [`IconRgba`], and
//! PNG encode of straight-alpha RGBA8 pixels.

use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    IWICBitmapFrameEncode, IWICImagingFactory, IWICPalette, IWICStream, WICBitmapDitherTypeNone,
    WICBitmapEncoderNoCache, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::{
    CreateStreamOnHGlobal, GetHGlobalFromStream, IPropertyBag2,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

use crate::icons::{IconRgba, bgra_to_premultiplied_rgba};
use crate::{ComGuard, Result, ShellWin32Error};

use super::PNG_MAGIC;

pub(in crate::tray) fn fnv1a_hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Decodes arbitrary WIC-supported image bytes (PNG/JPEG/ICO/BMP) into premultiplied [`IconRgba`].
pub(crate) fn decode_image_bytes_wic(bytes: &[u8]) -> Result<IconRgba> {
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

    let frame = unsafe { decoder.GetFrame(0) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapDecoder::GetFrame(0)", e))?;

    let mut width: u32 = 0;
    let mut height: u32 = 0;
    unsafe { frame.GetSize(&mut width, &mut height) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameDecode::GetSize", e))?;
    if width == 0 || height == 0 || width > 2048 || height > 2048 {
        return Err(ShellWin32Error::InvalidState(format!(
            "unsupported image dimensions {width}x{height}"
        )));
    }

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

/// Decodes `IconSnapshot` PNG bytes (`REG_BINARY` starting with `\x89PNG\r\n\x1a\n`) directly
/// into premultiplied [`IconRgba`] via Win32 WIC (`IWICImagingFactory`).
pub fn decode_png_bytes_wic(bytes: &[u8]) -> Result<IconRgba> {
    if bytes.len() < PNG_MAGIC.len() || &bytes[..PNG_MAGIC.len()] != PNG_MAGIC {
        return Err(ShellWin32Error::InvalidState(
            "IconSnapshot buffer does not start with PNG signature".into(),
        ));
    }
    decode_image_bytes_wic(bytes)
}

/// Encodes straight-alpha RGBA8 pixels (`width * height * 4`) into an in-memory PNG via Win32 WIC.
pub fn encode_rgba_png_wic(width: u32, height: u32, straight_rgba: &[u8]) -> Result<Vec<u8>> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| ShellWin32Error::InvalidState("PNG dimensions overflow".into()))?;
    if width == 0 || height == 0 || straight_rgba.len() != expected {
        return Err(ShellWin32Error::InvalidState(
            "invalid RGBA buffer length for encode_rgba_png_wic".into(),
        ));
    }

    let mut bgra = Vec::with_capacity(expected);
    for &[r, g, b, a] in straight_rgba.as_chunks::<4>().0 {
        bgra.extend_from_slice(&[b, g, r, a]);
    }

    let _com = ComGuard::init_sta();
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| ShellWin32Error::win32("CoCreateInstance(CLSID_WICImagingFactory)", e))?;

    let istream = unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true) }
        .map_err(|e| ShellWin32Error::win32("CreateStreamOnHGlobal", e))?;
    let encoder = unsafe { factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()) }
        .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateEncoder(PNG)", e))?;
    unsafe { encoder.Initialize(&istream, WICBitmapEncoderNoCache) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapEncoder::Initialize", e))?;

    let mut frame_opt: Option<IWICBitmapFrameEncode> = None;
    unsafe { encoder.CreateNewFrame(&mut frame_opt, std::ptr::null_mut()) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapEncoder::CreateNewFrame", e))?;
    let frame = frame_opt
        .ok_or_else(|| ShellWin32Error::InvalidState("CreateNewFrame returned None".into()))?;

    unsafe { frame.Initialize(None::<&IPropertyBag2>) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameEncode::Initialize", e))?;
    unsafe { frame.SetSize(width, height) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameEncode::SetSize", e))?;
    let mut pixel_format = GUID_WICPixelFormat32bppBGRA;
    unsafe { frame.SetPixelFormat(&mut pixel_format) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameEncode::SetPixelFormat", e))?;
    unsafe { frame.WritePixels(height, width * 4, &bgra) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameEncode::WritePixels", e))?;
    unsafe { frame.Commit() }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameEncode::Commit", e))?;
    unsafe { encoder.Commit() }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapEncoder::Commit", e))?;

    let hglobal = unsafe { GetHGlobalFromStream(&istream) }
        .map_err(|e| ShellWin32Error::win32("GetHGlobalFromStream", e))?;
    let raw_size = unsafe { GlobalSize(hglobal) };
    if raw_size == 0 {
        return Err(ShellWin32Error::InvalidState(
            "GlobalSize returned 0 for encoded PNG".into(),
        ));
    }
    let ptr = unsafe { GlobalLock(hglobal) } as *const u8;
    if ptr.is_null() {
        return Err(ShellWin32Error::InvalidState(
            "GlobalLock returned null for encoded PNG".into(),
        ));
    }
    let raw_slice = unsafe { std::slice::from_raw_parts(ptr, raw_size) };
    // Trim any HGlobal allocation slack right after the PNG IEND chunk (`IEND\xAE\x42\x60\x82`).
    let iend_sig = [b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82];
    let exact_len = raw_slice
        .windows(iend_sig.len())
        .rposition(|w| w == iend_sig)
        .map(|pos| pos + iend_sig.len())
        .unwrap_or(raw_size);
    let out = raw_slice[..exact_len].to_vec();
    unsafe {
        let _ = GlobalUnlock(hglobal);
    }
    Ok(out)
}
