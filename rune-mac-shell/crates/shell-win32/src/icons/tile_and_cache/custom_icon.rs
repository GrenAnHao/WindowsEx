use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FileOpenDialog,
    IFileOpenDialog, SIGDN_FILESYSPATH,
};
use windows::core::w;

use crate::raii::OwnedCoTaskMemPwstr;
use crate::{ComGuard, Result, ShellWin32Error};

use super::super::extract::{decode_largest_ico_or_image_bytes, extract_icon_from_path};
use super::super::normalize::{IconRgba, PixelBBox};
use super::squircle_math::sample_premul_filtered;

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
