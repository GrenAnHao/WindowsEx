//! Win32 Known Folder resolution, native `IFileOpenDialog` folder picker, local photo directory
//! enumeration, and bounded WIC image decoding/downscaling for the Photos Memories widget.

use std::ffi::c_void;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapFrameDecode,
    IWICBitmapSource, IWICImagingFactory, IWICPalette, IWICStream, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICBitmapTransformFlipHorizontal,
    WICBitmapTransformFlipVertical, WICBitmapTransformOptions, WICBitmapTransformRotate0,
    WICBitmapTransformRotate90, WICBitmapTransformRotate180, WICBitmapTransformRotate270,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Downloads, FOLDERID_Pictures, FOS_FORCEFILESYSTEM,
    FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    KF_FLAG_DEFAULT, SHGetKnownFolderPath, SIGDN_FILESYSPATH,
};
use windows::core::HSTRING;

use crate::raii::OwnedCoTaskMemPwstr;
use crate::{ComGuard, Result, ShellWin32Error};

const MAX_PHOTO_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_WIC_SOURCE_EDGE_PX: u32 = 16_384;
const MAX_PHOTO_LIST_LIMIT: usize = 128;

/// Metadata for a single local image file enumerated by [`list_photos_in_folder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotoFileEntry {
    pub path: PathBuf,
    pub stem: String,
    pub modified_unix_secs: u64,
}

/// Decoded straight-alpha RGBA8 bitmap ready for GPU upload via `load_straight_rgba`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedPhotoRgba {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Opens the native Win32 COM `IFileOpenDialog` in folder-picker mode (`FOS_PICKFOLDERS`).
///
/// Must be called from a dedicated STA worker thread (`ComGuard::init_sta()`) while any host
/// popover dismiss guard is temporarily paused so modal interaction never dismisses the sheet.
pub fn pick_folder_dialog(owner_hwnd: isize, title: &str) -> Option<PathBuf> {
    let _com = ComGuard::init_sta();
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;

    let existing_opts = unsafe { dialog.GetOptions() }.ok()?;
    let opts = existing_opts
        | FOS_PICKFOLDERS
        | FOS_FORCEFILESYSTEM
        | FOS_PATHMUSTEXIST
        | FOS_NOCHANGEDIR;
    unsafe { dialog.SetOptions(opts) }.ok()?;

    if !title.trim().is_empty() {
        let title_h = HSTRING::from(title.trim());
        let _ = unsafe { dialog.SetTitle(&title_h) };
    }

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

/// Resolves standard Windows Known Folders (`"pictures"`, `"desktop"`, `"downloads"`).
pub fn known_user_dir(kind: &str) -> Option<PathBuf> {
    let (folder_id, fallback_sub) = match kind.trim().to_ascii_lowercase().as_str() {
        "pictures" => (&FOLDERID_Pictures, "Pictures"),
        "desktop" => (&FOLDERID_Desktop, "Desktop"),
        "downloads" => (&FOLDERID_Downloads, "Downloads"),
        _ => return None,
    };

    let _com = ComGuard::init_sta();
    if let Ok(pwstr) = unsafe { SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None) }
        && let Some(guard) = OwnedCoTaskMemPwstr::from_raw(pwstr)
    {
        let path_str = guard.to_string_lossy();
        let trimmed = path_str.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }

    std::env::var_os("USERPROFILE").map(|profile| PathBuf::from(profile).join(fallback_sub))
}

fn is_supported_photo_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .is_some_and(|ext| {
            matches!(
                ext.as_str(),
                "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif"
            )
        })
}

fn system_time_to_unix_nanos(t: Option<SystemTime>) -> u128 {
    t.and_then(|st| st.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Lists non-hidden image files inside `dir`, sorted newest-first with deterministic filename tie-break.
pub fn list_photos_in_folder(dir: &Path, limit: usize) -> Vec<PhotoFileEntry> {
    let cap = limit.min(MAX_PHOTO_LIST_LIMIT);
    if cap == 0 || !dir.is_dir() {
        return Vec::new();
    }
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let hidden_or_system = FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0;
    let mut scored: Vec<(u128, PhotoFileEntry)> = Vec::new();

    for dir_entry in read_dir.flatten() {
        let name = dir_entry.file_name().to_string_lossy().into_owned();
        if name.is_empty()
            || name.starts_with('.')
            || name.eq_ignore_ascii_case("desktop.ini")
        {
            continue;
        }
        let path = dir_entry.path();
        if !is_supported_photo_extension(&path) {
            continue;
        }
        let Ok(meta) = dir_entry.metadata() else {
            continue;
        };
        if !meta.is_file() || (meta.file_attributes() & hidden_or_system) != 0 {
            continue;
        }
        let mtime_ns = system_time_to_unix_nanos(meta.modified().ok());
        let ctime_ns = system_time_to_unix_nanos(meta.created().ok());
        let effective_ns = mtime_ns.max(ctime_ns);
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&name)
            .to_string();

        scored.push((
            effective_ns,
            PhotoFileEntry {
                path,
                stem,
                modified_unix_secs: (effective_ns / 1_000_000_000) as u64,
            },
        ));
    }

    scored.sort_by(|(ts_a, a), (ts_b, b)| {
        ts_b.cmp(ts_a)
            .then_with(|| a.stem.to_ascii_lowercase().cmp(&b.stem.to_ascii_lowercase()))
    });
    scored.truncate(cap);
    scored.into_iter().map(|(_, entry)| entry).collect()
}

fn parse_tiff_exif_orientation(tiff: &[u8]) -> Option<u16> {
    if tiff.len() < 14 {
        return None;
    }
    let le = match &tiff[0..4] {
        [b'I', b'I', 0x2A, 0x00] => true,
        [b'M', b'M', 0x00, 0x2A] => false,
        _ => return None,
    };
    let rd16 = |off: usize| -> Option<u16> {
        let b: [u8; 2] = tiff.get(off..off.checked_add(2)?)?.try_into().ok()?;
        Some(if le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let rd32 = |off: usize| -> Option<u32> {
        let b: [u8; 4] = tiff.get(off..off.checked_add(4)?)?.try_into().ok()?;
        Some(if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    };
    let ifd_off = rd32(4)? as usize;
    let count = usize::from(rd16(ifd_off)?).min(128);
    let entries_base = ifd_off.checked_add(2)?;
    for i in 0..count {
        let e = entries_base.checked_add(i * 12)?;
        if rd16(e)? == 0x0112 {
            let orient = rd16(e + 8)?;
            if (1..=8).contains(&orient) {
                return Some(orient);
            }
        }
    }
    None
}

pub(crate) fn extract_exif_orientation(bytes: &[u8], frame: Option<&IWICBitmapFrameDecode>) -> u16 {
    // 1. Direct JPEG APP1 (`FF E1 <len> "Exif\0\0"`) scan.
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut pos = 2usize;
        while pos + 4 <= bytes.len() && bytes[pos] == 0xFF {
            let marker = bytes[pos + 1];
            if marker == 0xFF {
                pos += 1;
                continue;
            }
            if marker == 0xDA || marker == 0xD9 {
                break;
            }
            let seg_len = u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]) as usize;
            if seg_len < 2 || pos + 2 + seg_len > bytes.len() {
                break;
            }
            if marker == 0xE1
                && seg_len >= 8
                && &bytes[pos + 4..pos + 10] == b"Exif\0\0"
                && let Some(orient) =
                    parse_tiff_exif_orientation(&bytes[pos + 10..pos + 2 + seg_len])
            {
                return orient;
            }
            pos += 2 + seg_len;
        }
    }
    // 2. Direct WebP RIFF `EXIF` chunk scan.
    if bytes.len() >= 20 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let mut pos = 12usize;
        while pos + 8 <= bytes.len() {
            let chunk_id = &bytes[pos..pos + 4];
            let chunk_len = u32::from_le_bytes([
                bytes[pos + 4],
                bytes[pos + 5],
                bytes[pos + 6],
                bytes[pos + 7],
            ]) as usize;
            let payload_start = pos + 8;
            let Some(payload_end) = payload_start.checked_add(chunk_len) else {
                break;
            };
            if payload_end > bytes.len() {
                break;
            }
            if chunk_id == b"EXIF" {
                let payload = &bytes[payload_start..payload_end];
                let tiff = payload.strip_prefix(b"Exif\0\0").unwrap_or(payload);
                if let Some(orient) = parse_tiff_exif_orientation(tiff) {
                    return orient;
                }
            }
            pos = payload_end + (chunk_len & 1);
        }
    }
    // 3. Fallback to WIC metadata query reader.
    if let Some(f) = frame
        && let Ok(reader) = unsafe { f.GetMetadataQueryReader() }
    {
        for query in ["/app1/ifd/{ushort=274}", "/ifd/{ushort=274}"] {
            let q = HSTRING::from(query);
            let mut prop = PROPVARIANT::default();
            if unsafe { reader.GetMetadataByName(&q, &mut prop) }.is_ok()
                && let Ok(v) = prop.to_string().trim().parse::<u16>()
                && (1..=8).contains(&v)
            {
                return v;
            }
        }
    }
    1
}

pub(crate) fn exif_orientation_to_wic_transform(orientation: u16) -> WICBitmapTransformOptions {
    match orientation {
        2 => WICBitmapTransformFlipHorizontal,
        3 => WICBitmapTransformRotate180,
        4 => WICBitmapTransformFlipVertical,
        5 => WICBitmapTransformOptions(
            WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0,
        ),
        6 => WICBitmapTransformRotate90,
        7 => WICBitmapTransformOptions(
            WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0,
        ),
        8 => WICBitmapTransformRotate270,
        _ => WICBitmapTransformRotate0,
    }
}

pub(crate) fn unpremultiply_pbgra_to_straight_rgba(pbgra: &[u8]) -> Vec<u8> {
    let pixels = pbgra.as_chunks::<4>().0;
    let mut rgba = Vec::with_capacity(pixels.len() * 4);
    for &[b_pm, g_pm, r_pm, a] in pixels {
        if a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            rgba.extend_from_slice(&[r_pm, g_pm, b_pm, 255]);
        } else {
            let a32 = u32::from(a);
            let half = a32 / 2;
            let r = ((u32::from(r_pm) * 255 + half) / a32).min(255) as u8;
            let g = ((u32::from(g_pm) * 255 + half) / a32).min(255) as u8;
            let b = ((u32::from(b_pm) * 255 + half) / a32).min(255) as u8;
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    rgba
}

/// Decodes a local image file via Win32 WIC, applying EXIF orientation and scaling down
/// proportionally in premultiplied `32bppPBGRA` space so `max(w, h) <= max_edge_px`,
/// returning straight-alpha RGBA8 pixels suitable for `rune::Pixels`.
pub fn decode_photo_file_rgba(path: &Path, max_edge_px: u32) -> Result<DecodedPhotoRgba> {
    let meta = std::fs::metadata(path)
        .map_err(|e| ShellWin32Error::InvalidState(format!("photo metadata failed: {e}")))?;
    if !meta.is_file() {
        return Err(ShellWin32Error::InvalidState("photo path is not a file".into()));
    }
    if meta.len() == 0 || meta.len() > MAX_PHOTO_FILE_BYTES {
        return Err(ShellWin32Error::InvalidState(format!(
            "photo file size out of range ({} bytes)",
            meta.len()
        )));
    }
    let bytes = std::fs::read(path)
        .map_err(|e| ShellWin32Error::InvalidState(format!("photo read failed: {e}")))?;

    let _com = ComGuard::init_sta();
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| ShellWin32Error::win32("CoCreateInstance(CLSID_WICImagingFactory)", e))?;
    let stream: IWICStream = unsafe { factory.CreateStream() }
        .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateStream", e))?;
    unsafe { stream.InitializeFromMemory(&bytes) }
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

    let orientation = extract_exif_orientation(&bytes, Some(&frame));
    let transform = exif_orientation_to_wic_transform(orientation);
    let oriented_source: IWICBitmapSource = if transform != WICBitmapTransformRotate0 {
        let rotator = unsafe { factory.CreateBitmapFlipRotator() }
            .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateBitmapFlipRotator", e))?;
        if unsafe { rotator.Initialize(&frame, transform) }.is_ok() {
            rotator.into()
        } else {
            frame.into()
        }
    } else {
        frame.into()
    };

    let mut width: u32 = 0;
    let mut height: u32 = 0;
    unsafe { oriented_source.GetSize(&mut width, &mut height) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapSource::GetSize", e))?;
    if width == 0
        || height == 0
        || width > MAX_WIC_SOURCE_EDGE_PX
        || height > MAX_WIC_SOURCE_EDGE_PX
    {
        return Err(ShellWin32Error::InvalidState(format!(
            "unsupported photo dimensions {width}x{height}"
        )));
    }

    // Convert to premultiplied `32bppPBGRA` BEFORE `IWICBitmapScaler` so transparent `(0,0,0,0)`
    // neighbors never bleed dark straight-alpha halos into semi-transparent edges.
    let premul_converter = unsafe { factory.CreateFormatConverter() }
        .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateFormatConverter", e))?;
    unsafe {
        premul_converter.Initialize(
            &oriented_source,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None::<&IWICPalette>,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|e| ShellWin32Error::win32("IWICFormatConverter::Initialize(32bppPBGRA)", e))?;
    let premul_source: IWICBitmapSource = premul_converter.into();

    let cap = max_edge_px.max(64);
    let max_dim = width.max(height);
    let (dst_w, dst_h, final_source): (u32, u32, IWICBitmapSource) = if max_dim > cap {
        let scale = f64::from(cap) / f64::from(max_dim);
        let tw = ((f64::from(width) * scale).round() as u32).max(1);
        let th = ((f64::from(height) * scale).round() as u32).max(1);
        let scaler = unsafe { factory.CreateBitmapScaler() }
            .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateBitmapScaler", e))?;
        unsafe { scaler.Initialize(&premul_source, tw, th, WICBitmapInterpolationModeFant) }
            .map_err(|e| ShellWin32Error::win32("IWICBitmapScaler::Initialize", e))?;
        (tw, th, scaler.into())
    } else {
        (width, height, premul_source)
    };

    let stride = dst_w
        .checked_mul(4)
        .ok_or_else(|| ShellWin32Error::InvalidState("photo stride overflow".into()))?;
    let total_bytes = (stride as usize)
        .checked_mul(dst_h as usize)
        .ok_or_else(|| ShellWin32Error::InvalidState("photo byte size overflow".into()))?;
    let mut pbgra = vec![0u8; total_bytes];
    unsafe { final_source.CopyPixels(std::ptr::null(), stride, &mut pbgra) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapSource::CopyPixels", e))?;

    let rgba = unpremultiply_pbgra_to_straight_rgba(&pbgra);
    Ok(DecodedPhotoRgba {
        width: dst_w,
        height: dst_h,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_and_decode_local_png_round_trip_and_downscale() {
        let tmp = std::env::temp_dir().join(format!(
            "rune_photo_loader_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("create temp dir");

        let mut pixels = Vec::with_capacity(128 * 64 * 4);
        for y in 0..64u8 {
            for x in 0..128u8 {
                pixels.extend_from_slice(&[x.saturating_mul(2), y.saturating_mul(4), 180, 255]);
            }
        }
        let png = crate::encode_rgba_png_wic(128, 64, &pixels).expect("encode PNG");
        let photo_path = tmp.join("mountain_sunset.png");
        std::fs::write(&photo_path, png).expect("write PNG");
        std::fs::write(tmp.join("desktop.ini"), b"[.ShellClassInfo]").expect("write desktop.ini");
        std::fs::write(tmp.join("notes.txt"), b"ignored").expect("write txt");

        let list = list_photos_in_folder(&tmp, 16);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].stem, "mountain_sunset");
        assert_eq!(list[0].path, photo_path);

        let full = decode_photo_file_rgba(&photo_path, 512).expect("decode full");
        assert_eq!((full.width, full.height), (128, 64));
        assert_eq!(full.rgba.len(), 128 * 64 * 4);

        let scaled = decode_photo_file_rgba(&photo_path, 64).expect("decode downscaled");
        assert_eq!((scaled.width, scaled.height), (64, 32));
        assert_eq!(scaled.rgba.len(), 64 * 32 * 4);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn extract_exif_orientation_parses_jpeg_app1_and_unpremultiplies_cleanly() {
        // Minimal JPEG SOI + APP1 Exif (little-endian TIFF IFD0 with 1 tag: 0x0112 SHORT count=1 val=6).
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        let mut app1 = Vec::new();
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(b"II"); // little-endian
        app1.extend_from_slice(&42u16.to_le_bytes());
        app1.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset = 8
        app1.extend_from_slice(&1u16.to_le_bytes()); // 1 entry
        app1.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation tag
        app1.extend_from_slice(&3u16.to_le_bytes()); // Type = SHORT
        app1.extend_from_slice(&1u32.to_le_bytes()); // Count = 1
        app1.extend_from_slice(&6u16.to_le_bytes()); // Value = 6 (Rotate 90 CW)
        app1.extend_from_slice(&0u16.to_le_bytes()); // padding
        app1.extend_from_slice(&0u32.to_le_bytes()); // next IFD
        let seg_len = (app1.len() + 2) as u16;
        jpeg.extend_from_slice(&seg_len.to_be_bytes());
        jpeg.extend_from_slice(&app1);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);

        assert_eq!(extract_exif_orientation(&jpeg, None), 6);
        assert_eq!(
            exif_orientation_to_wic_transform(6),
            WICBitmapTransformRotate90
        );

        // Premultiplied PBGRA [B=0, G=64, R=128, A=128] -> straight RGBA [R=255, G=128, B=0, A=128],
        // and transparent [0, 0, 0, 0] stays [0, 0, 0, 0].
        let rgba = unpremultiply_pbgra_to_straight_rgba(&[0, 64, 128, 128, 0, 0, 0, 0]);
        assert_eq!(rgba, vec![255, 128, 0, 128, 0, 0, 0, 0]);
    }
}
