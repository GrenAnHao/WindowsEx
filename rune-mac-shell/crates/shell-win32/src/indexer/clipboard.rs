use std::mem::size_of;

use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::core::HSTRING;

use crate::raii::OwnedHGlobal;
use crate::{Result, ShellWin32Error};

// ---------------------------------------------------------------------------
// Win32 Unicode Clipboard (`copy_text_to_clipboard`)
// ---------------------------------------------------------------------------

struct ClipboardGuard;
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Copies UTF-8 `text` to the Windows system clipboard as `CF_UNICODETEXT`.
pub fn copy_text_to_clipboard(text: &str) -> Result<()> {
    let wide_h = HSTRING::from(text);
    let wide: &[u16] = &wide_h;
    let byte_len = (wide.len() + 1) * size_of::<u16>();

    unsafe { OpenClipboard(None) }.map_err(|e| ShellWin32Error::win32("OpenClipboard", e))?;
    let _clip_guard = ClipboardGuard;

    unsafe { EmptyClipboard() }.map_err(|e| ShellWin32Error::win32("EmptyClipboard", e))?;

    let hglobal: HGLOBAL = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) }
        .map_err(|e| ShellWin32Error::win32("GlobalAlloc", e))?;
    let mut hglobal_guard = OwnedHGlobal::new(hglobal);

    let locked = unsafe { GlobalLock(hglobal_guard.handle()) } as *mut u16;
    if locked.is_null() {
        return Err(ShellWin32Error::InvalidState(
            "GlobalLock returned null".into(),
        ));
    }

    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr(), locked, wide.len());
        *locked.add(wide.len()) = 0;
        let _ = GlobalUnlock(hglobal_guard.handle());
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
