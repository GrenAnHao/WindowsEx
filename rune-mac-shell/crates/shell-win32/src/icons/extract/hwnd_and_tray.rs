use std::ffi::c_void;
use std::path::Path;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::{
    GCLP_HICON, GCLP_HICONSM, GetClassLongPtrW, HICON, ICON_BIG, ICON_SMALL, ICON_SMALL2,
    SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_GETICON,
};

use crate::raii::{OwnedHIcon, OwnedIconInfo, OwnedScreenDc};
use crate::{ComGuard, Result, ShellWin32Error};

use super::super::normalize::{
    IconRgba, WM_GETICON_TIMEOUT_MS, bgra_to_premultiplied_rgba, hicon_to_rgba_dual_bg,
    pad_rgba_to_square, read_hbitmap_bgra,
};
use super::path_and_url::{expand_env_strings, normalize_shell_parsing_path};
use super::uwp_and_alias::resolve_app_exec_alias;
use super::wic_and_pe::{
    extract_icon_from_shell_item_raw, extract_path_via_shil_jumbo_raw, extract_pe_icon_raw,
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
            .or_else(|| extract_path_via_shil_jumbo_raw(&normalized))
    } else {
        extract_path_via_shil_jumbo_raw(&normalized)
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
