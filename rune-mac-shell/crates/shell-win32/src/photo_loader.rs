//! Win32 Known Folder resolution, native `IFileOpenDialog` folder picker, local photo directory
//! enumeration, and bounded WIC image decoding/downscaling for the Photos Memories widget.

use std::ffi::c_void;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmapSource, IWICImagingFactory,
    IWICPalette, IWICStream, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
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

/// Decodes a local image file via Win32 WIC, scaling down proportionally so `max(w, h) <= max_edge_px`,
/// and returns straight-alpha RGBA8 pixels suitable for `rune::Pixels`.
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

    let mut width: u32 = 0;
    let mut height: u32 = 0;
    unsafe { frame.GetSize(&mut width, &mut height) }
        .map_err(|e| ShellWin32Error::win32("IWICBitmapFrameDecode::GetSize", e))?;
    if width == 0
        || height == 0
        || width > MAX_WIC_SOURCE_EDGE_PX
        || height > MAX_WIC_SOURCE_EDGE_PX
    {
        return Err(ShellWin32Error::InvalidState(format!(
            "unsupported photo dimensions {width}x{height}"
        )));
    }

    let cap = max_edge_px.max(64);
    let max_dim = width.max(height);
    let (dst_w, dst_h, source): (u32, u32, IWICBitmapSource) = if max_dim > cap {
        let scale = f64::from(cap) / f64::from(max_dim);
        let tw = ((f64::from(width) * scale).round() as u32).max(1);
        let th = ((f64::from(height) * scale).round() as u32).max(1);
        let scaler = unsafe { factory.CreateBitmapScaler() }
            .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateBitmapScaler", e))?;
        unsafe { scaler.Initialize(&frame, tw, th, WICBitmapInterpolationModeFant) }
            .map_err(|e| ShellWin32Error::win32("IWICBitmapScaler::Initialize", e))?;
        (tw, th, scaler.into())
    } else {
        (width, height, frame.into())
    };

    let converter = unsafe { factory.CreateFormatConverter() }
        .map_err(|e| ShellWin32Error::win32("IWICImagingFactory::CreateFormatConverter", e))?;
    unsafe {
        converter.Initialize(
            &source,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None::<&IWICPalette>,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|e| ShellWin32Error::win32("IWICFormatConverter::Initialize(32bppBGRA)", e))?;

    let stride = dst_w
        .checked_mul(4)
        .ok_or_else(|| ShellWin32Error::InvalidState("photo stride overflow".into()))?;
    let total_bytes = (stride as usize)
        .checked_mul(dst_h as usize)
        .ok_or_else(|| ShellWin32Error::InvalidState("photo byte size overflow".into()))?;
    let mut bgra = vec![0u8; total_bytes];
    unsafe { converter.CopyPixels(std::ptr::null(), stride, &mut bgra) }
        .map_err(|e| ShellWin32Error::win32("IWICFormatConverter::CopyPixels", e))?;

    let mut rgba = Vec::with_capacity(total_bytes);
    for &[b, g, r, a] in bgra.as_chunks::<4>().0 {
        rgba.extend_from_slice(&[r, g, b, a]);
    }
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
}
