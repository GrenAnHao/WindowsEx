use std::mem::size_of;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::core::HSTRING;

use crate::raii::OwnedHGlobal;
use crate::{Result, ShellWin32Error};

// ---------------------------------------------------------------------------
// Win32 Unicode Clipboard (`copy_text_to_clipboard`)
// ---------------------------------------------------------------------------

static PROCESS_CLIPBOARD_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[inline]
fn process_clipboard_lock() -> &'static Mutex<()> {
    PROCESS_CLIPBOARD_LOCK.get_or_init(|| Mutex::new(()))
}

struct ClipboardGuard;
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

struct GlobalLockGuard(HGLOBAL);
impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = GlobalUnlock(self.0);
        }
    }
}

/// Copies UTF-8 `text` to the Windows system clipboard as `CF_UNICODETEXT`.
pub fn copy_text_to_clipboard(text: &str) -> Result<()> {
    let wide_h = HSTRING::from(text);
    let wide: &[u16] = &wide_h;
    let byte_len = (wide.len() + 1) * size_of::<u16>();

    let _proc_clip_lock = process_clipboard_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    unsafe { OpenClipboard(None) }.map_err(|e| ShellWin32Error::win32("OpenClipboard", e))?;
    let _clip_guard = ClipboardGuard;

    unsafe { EmptyClipboard() }.map_err(|e| ShellWin32Error::win32("EmptyClipboard", e))?;

    let hglobal: HGLOBAL = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) }
        .map_err(|e| ShellWin32Error::win32("GlobalAlloc", e))?;
    let mut hglobal_guard = OwnedHGlobal::new(hglobal);

    {
        let locked = unsafe { GlobalLock(hglobal_guard.handle()) } as *mut u16;
        if locked.is_null() {
            return Err(ShellWin32Error::InvalidState(
                "GlobalLock returned null".into(),
            ));
        }
        let _lock_guard = GlobalLockGuard(hglobal_guard.handle());
        unsafe {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), locked, wide.len());
            *locked.add(wide.len()) = 0;
        }
    }

    unsafe {
        SetClipboardData(
            CF_UNICODETEXT.0 as u32,
            Some(HANDLE(hglobal_guard.handle().0)),
        )
    }
    .map_err(|e| ShellWin32Error::win32("SetClipboardData", e))?;

    // Ownership of `hglobal` transferred to the Windows clipboard on success.
    let _ = hglobal_guard.defuse();
    Ok(())
}

/// Returns the lock-free kernel clipboard sequence counter (zero `OpenClipboard` contention).
#[inline]
pub fn clipboard_sequence_number() -> u32 {
    // SAFETY: `GetClipboardSequenceNumber` takes no parameters and never blocks on clipboard ownership.
    unsafe { GetClipboardSequenceNumber() }
}

/// Reads plain `CF_UNICODETEXT` from the clipboard without blocking (returns `None` when locked
/// or unavailable), truncated safely to `max_chars` Unicode scalar values.
pub fn try_read_clipboard_text_preview(max_chars: usize) -> Option<String> {
    if max_chars == 0 {
        return None;
    }
    let _proc_clip_lock = process_clipboard_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_err() {
            return None;
        }
        if OpenClipboard(None).is_err() {
            return None;
        }
    }
    let _clip_guard = ClipboardGuard;
    unsafe {
        let Ok(handle) = GetClipboardData(CF_UNICODETEXT.0 as u32) else {
            return None;
        };
        let hglobal = HGLOBAL(handle.0);
        if hglobal.0.is_null() {
            return None;
        }
        let ptr = GlobalLock(hglobal) as *const u16;
        if ptr.is_null() {
            return None;
        }
        let _lock_guard = GlobalLockGuard(hglobal);
        let byte_len = GlobalSize(hglobal);
        if byte_len < size_of::<u16>() {
            return None;
        }
        let max_u16 = (byte_len / size_of::<u16>()).min(4096);
        let slice = std::slice::from_raw_parts(ptr, max_u16);
        let nul_pos = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let text = String::from_utf16_lossy(&slice[..nul_pos]);
        Some(text.chars().take(max_chars).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_try_read_clipboard_text_preview_is_thread_safe() {
        let handles: Vec<_> = (0..12)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..100 {
                        let _ = try_read_clipboard_text_preview(300);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("clipboard worker thread panicked");
        }
    }
}
