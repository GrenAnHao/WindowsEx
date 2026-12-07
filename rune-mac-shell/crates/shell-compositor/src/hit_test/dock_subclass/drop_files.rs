//! `WM_DROPFILES` decoding (`HDROP` + `DragFinish` RAII guard) and bounded UTF-16 string helpers.

use std::path::PathBuf;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, HDROP};

use crate::Result;
use crate::window_style::{get_hwnd_dpi_scale, validate_hwnd};

use super::events::DockDropFilesEvent;

/// Enables or disables `DragAcceptFiles` (`WM_DROPFILES`) on `hwnd`.
pub fn set_drag_accept_files(hwnd: isize, accept: bool) -> Result<()> {
    let hwnd_win = validate_hwnd(hwnd)?;
    // SAFETY: `hwnd_win` passed `IsWindow` validation.
    unsafe {
        DragAcceptFiles(hwnd_win, accept);
    }
    Ok(())
}

struct HdropFinishGuard(HDROP);

impl Drop for HdropFinishGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: `self.0` is a valid `HDROP` from `WM_DROPFILES` owned until `DragFinish`.
            unsafe {
                DragFinish(self.0);
            }
        }
    }
}

/// Decodes a UTF-16 slice up to the first NUL (`0`) code unit, avoiding embedded NULs from
/// fixed-size or oversized Win32 output buffers.
pub(in crate::hit_test) fn decode_utf16_nul_truncated(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Decodes a bounded NUL-terminated UTF-16 string pointer into a `String`, returning `None` for
/// null pointers or empty strings.
///
/// # Safety
/// When `ptr` is non-null, it must point to a readable NUL-terminated UTF-16 string in the current
/// process address space (bounded by `max_chars` code units before NUL).
pub(in crate::hit_test) unsafe fn decode_utf16_ptr_bounded(
    ptr: *const u16,
    max_chars: usize,
) -> Option<String> {
    if ptr.is_null() || max_chars == 0 {
        return None;
    }
    let mut len = 0usize;
    while len < max_chars {
        // SAFETY: Caller guarantees `ptr` is readable up to the terminating NUL within `max_chars`.
        let ch = unsafe { *ptr.add(len) };
        if ch == 0 {
            break;
        }
        len += 1;
    }
    if len == 0 {
        return None;
    }
    // SAFETY: `len` code units starting at `ptr` were verified readable and non-NUL above.
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    Some(decode_utf16_nul_truncated(slice))
}

pub(super) fn decode_drop_files(hwnd: HWND, hdrop: HDROP) -> DockDropFilesEvent {
    let _finish = HdropFinishGuard(hdrop);
    let mut pt = POINT::default();
    unsafe {
        let _ = DragQueryPoint(hdrop, &mut pt);
    }
    let scale = get_hwnd_dpi_scale(hwnd.0 as isize).max(0.5);
    let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
    let mut paths = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let len = unsafe { DragQueryFileW(hdrop, idx, None) };
        if len == 0 {
            continue;
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let written = unsafe { DragQueryFileW(hdrop, idx, Some(&mut buf)) };
        if written > 0 {
            let valid_len = (written as usize).min(buf.len());
            let s = decode_utf16_nul_truncated(&buf[..valid_len]);
            if !s.is_empty() {
                paths.push(PathBuf::from(s));
            }
        }
    }
    DockDropFilesEvent {
        paths,
        client_x_px: pt.x,
        client_y_px: pt.y,
        client_x_dip: pt.x as f32 / scale,
        client_y_dip: pt.y as f32 / scale,
        dpi_scale: scale,
    }
}
