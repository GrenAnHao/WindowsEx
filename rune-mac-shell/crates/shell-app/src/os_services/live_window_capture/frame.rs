//! Acquired WGC frame handle and visible-crop geometry (stripping Windows' invisible resize
//! border via `DWMWA_EXTENDED_FRAME_BOUNDS`).

use std::ffi::c_void;
use std::mem::size_of;

use windows::Graphics::Capture::Direct3D11CaptureFrame;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindow};
use windows_core::Interface;

use super::super::raii_handles::is_process_shutting_down;

/// Owned WGC frame acquired by the consumer thread.
///
/// Holds the underlying [`Direct3D11CaptureFrame`] alive so its GPU texture remains valid until
/// this handle is dropped; `Drop` explicitly invokes `Direct3D11CaptureFrame::Close()` to return
/// the buffer to WGC's 2-slot frame pool immediately.
pub struct AcquiredWgcFrame {
    pub(super) frame: Direct3D11CaptureFrame,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) seq: u64,
}

impl AcquiredWgcFrame {
    /// Extracts the underlying GPU [`ID3D11Texture2D`] via `IDirect3DDxgiInterfaceAccess`
    /// without copying pixels to CPU memory.
    pub fn texture(&self) -> Result<ID3D11Texture2D, String> {
        let surface = self
            .frame
            .Surface()
            .map_err(|e| format!("WGC Direct3D11CaptureFrame::Surface failed: {e}"))?;
        let access: IDirect3DDxgiInterfaceAccess = surface
            .cast()
            .map_err(|e| format!("WGC IDirect3DDxgiInterfaceAccess cast failed: {e}"))?;
        unsafe { access.GetInterface::<ID3D11Texture2D>() }
            .map_err(|e| format!("WGC GetInterface<ID3D11Texture2D> failed: {e}"))
    }

    /// Returns the valid top-left content dimensions `(width, height)` reported by WGC for this frame.
    #[inline]
    pub fn content_size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Monotonic arrival sequence number assigned when this frame entered the mailbox.
    #[inline]
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Computes `(crop_x, crop_y, vis_w, vis_h)` stripping Windows 10/11's ~7 DIP invisible
    /// resize border (`DWMWA_EXTENDED_FRAME_BOUNDS` vs `GetWindowRect`), clamped to the actual
    /// captured frame/texture dimensions so the Genie sheet aligns 1:1 with `win_rect`.
    pub fn visible_crop_for_hwnd(&self, hwnd: isize) -> Option<(u32, u32, u32, u32)> {
        if hwnd == 0 {
            return None;
        }
        let h = HWND(hwnd as *mut c_void);
        if !unsafe { IsWindow(Some(h)) }.as_bool() {
            return None;
        }
        let (raw_rc, vis_rc) = query_window_raw_and_extended_rects(h)?;
        let (eff_w, eff_h) = self.effective_texture_bounds();
        compute_visible_crop(raw_rc, vis_rc, eff_w, eff_h)
    }

    pub(super) fn effective_texture_bounds(&self) -> (u32, u32) {
        if let Ok(tex) = self.texture() {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe {
                tex.GetDesc(&mut desc);
            }
            if desc.Width > 0 && desc.Height > 0 {
                return (self.width.min(desc.Width), self.height.min(desc.Height));
            }
        }
        (self.width, self.height)
    }
}

impl Drop for AcquiredWgcFrame {
    fn drop(&mut self) {
        if !is_process_shutting_down() {
            let _ = self.frame.Close();
        }
    }
}

/// Pure helper computing `(crop_x, crop_y, vis_w, vis_h)` inside a WGC texture of size
/// `(content_w, content_h)` from `GetWindowRect` (`raw_rc`) and `DWMWA_EXTENDED_FRAME_BOUNDS`
/// (`vis_rc`).
///
/// Handles:
/// - Standard Win10/11 windows with ~7 DIP invisible resize borders on left/right/bottom;
/// - Maximized windows whether WGC captured full `GetWindowRect` (with off-screen 8px border)
///   or an already extended-frame-trimmed surface (`content_size == vis_size`);
/// - Mid-resize clamping when `content_size` lags behind the latest `RECT`;
/// - Invalid / empty rectangles (returns `None`).
pub fn compute_visible_crop(
    raw_rc: RECT,
    vis_rc: RECT,
    content_w: u32,
    content_h: u32,
) -> Option<(u32, u32, u32, u32)> {
    if content_w == 0 || content_h == 0 {
        return None;
    }

    let raw_w = raw_rc.right.checked_sub(raw_rc.left)?;
    let raw_h = raw_rc.bottom.checked_sub(raw_rc.top)?;
    let vis_w = vis_rc.right.checked_sub(vis_rc.left)?;
    let vis_h = vis_rc.bottom.checked_sub(vis_rc.top)?;

    if raw_w <= 0 || raw_h <= 0 || vis_w <= 0 || vis_h <= 0 {
        return None;
    }

    // Some maximized / clipped DWM surfaces are delivered by WGC already trimmed to
    // `DWMWA_EXTENDED_FRAME_BOUNDS` (`content_size == vis_size`) even though `GetWindowRect`
    // includes off-screen resize borders (`raw_size > vis_size`). Avoid double-cropping those.
    let content_matches_vis = (i64::from(content_w) - i64::from(vis_w)).abs() <= 1
        && (i64::from(content_h) - i64::from(vis_h)).abs() <= 1;
    let raw_has_extra_border = (raw_w - vis_w) >= 4 || (raw_h - vis_h) >= 4;
    if content_matches_vis && raw_has_extra_border {
        return Some((0, 0, content_w, content_h));
    }

    let crop_x = vis_rc.left.saturating_sub(raw_rc.left).max(0) as u32;
    let crop_y = vis_rc.top.saturating_sub(raw_rc.top).max(0) as u32;

    if crop_x >= content_w || crop_y >= content_h {
        return None;
    }

    let max_w = content_w - crop_x;
    let max_h = content_h - crop_y;
    let out_w = (vis_w as u32).min(max_w);
    let out_h = (vis_h as u32).min(max_h);

    if out_w == 0 || out_h == 0 {
        return None;
    }

    Some((crop_x, crop_y, out_w, out_h))
}

pub(super) fn query_window_raw_and_extended_rects(hwnd: HWND) -> Option<(RECT, RECT)> {
    let mut raw_rc = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut raw_rc) }.ok()?;
    let mut vis_rc = RECT::default();
    let dwm_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut vis_rc as *mut RECT).cast::<c_void>(),
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if !dwm_ok {
        vis_rc = raw_rc;
    }
    Some((raw_rc, vis_rc))
}
