//! Consolidated Win32 RAII handle guards and `windows_link::link!` NTDLL bindings.
//!
//! Re-exports all RAII wrappers from [`shell_win32::raii`] and adds:
//! - [`OwnedKernelHandle`] backed by [`windows::core::Owned<HANDLE>`],
//! - [`OwnedLocalPwstr`] (`LocalFree` RAII guard for `GetThreadDescription` buffers),
//! - [`query_thread_win32_start_address`] via `windows_link::link!("ntdll.dll" ...)`,
//! - [`is_process_shutting_down`] via `RtlDllShutdownInProgress` (prevents COM/RPC shutdown
//!   deadlocks inside `Drop` handlers).

use std::ffi::c_void;
use std::mem::size_of;

pub use shell_win32::raii::*;

use windows::Win32::Foundation::HANDLE;
use windows::core::Owned;

/// `THREADINFOCLASS::ThreadQuerySetWin32StartAddress`.
const THREAD_QUERY_SET_WIN32_START_ADDRESS: u32 = 9;

windows_link::link!(
    "ntdll.dll" "system" fn NtQueryInformationThread(
        thread_handle: HANDLE,
        thread_info_class: u32,
        thread_info: *mut c_void,
        thread_info_length: u32,
        return_length: *mut u32
    ) -> i32
);

windows_link::link!(
    "ntdll.dll" "system" fn RtlDllShutdownInProgress() -> u8
);

/// Returns `true` while Windows is executing `ExitProcess` / `LdrShutdownProcess`.
///
/// During process teardown, background COM/RPC worker threads have already been terminated; `Drop`
/// guards must skip cross-apartment COM unregistration calls to avoid shutdown deadlocks.
#[inline]
pub fn is_process_shutting_down() -> bool {
    unsafe { RtlDllShutdownInProgress() != 0 }
}

/// RAII wrapper around a Win32 kernel `HANDLE` backed by [`windows::core::Owned<HANDLE>`].
///
/// Guarantees `CloseHandle` runs automatically via `windows_core::Free` on scope exit or unwind.
#[derive(Debug)]
pub struct OwnedKernelHandle(Owned<HANDLE>);

// SAFETY: Win32 kernel object handles (`Event`, `Thread`, `Process`, `Toolhelp32Snapshot`, etc.)
// are process-global handles valid across threads when externally synchronized.
unsafe impl Send for OwnedKernelHandle {}

impl OwnedKernelHandle {
    /// Takes ownership of `handle` if it is neither null nor `INVALID_HANDLE_VALUE`.
    #[inline]
    pub fn from_valid(handle: HANDLE) -> Option<Self> {
        if handle.is_invalid() || handle.0.is_null() {
            None
        } else {
            // SAFETY: Caller hands over an open, valid kernel handle to be closed on drop.
            Some(Self(unsafe { Owned::new(handle) }))
        }
    }

    /// Returns the underlying raw Win32 `HANDLE` without relinquishing ownership.
    #[inline]
    pub fn raw(&self) -> HANDLE {
        *self.0
    }

    /// Borrows the inner [`windows::core::Owned<HANDLE>`].
    #[inline]
    pub fn as_owned(&self) -> &Owned<HANDLE> {
        &self.0
    }
}

/// Queries the Win32 start address of `thread_handle` via `ntdll!NtQueryInformationThread`
/// (`ThreadQuerySetWin32StartAddress = 9`).
///
/// Returns `None` if `thread_handle` is invalid, access is denied, or the reported start address
/// is zero.
pub fn query_thread_win32_start_address(thread_handle: HANDLE) -> Option<usize> {
    if thread_handle.0.is_null() {
        return None;
    }
    let mut start_addr: usize = 0;
    let mut ret_len: u32 = 0;
    let status = unsafe {
        NtQueryInformationThread(
            thread_handle,
            THREAD_QUERY_SET_WIN32_START_ADDRESS,
            (&mut start_addr as *mut usize).cast::<c_void>(),
            size_of::<usize>() as u32,
            &mut ret_len,
        )
    };
    (status >= 0 && start_addr != 0).then_some(start_addr)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::System::Threading::{CreateEventW, GetCurrentThread};
    use windows::core::PCWSTR;

    use super::*;

    #[test]
    fn owned_kernel_handle_closes_real_event_and_rejects_invalid() {
        assert!(OwnedKernelHandle::from_valid(HANDLE::default()).is_none());
        assert!(OwnedKernelHandle::from_valid(INVALID_HANDLE_VALUE).is_none());

        let raw = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .expect("CreateEventW should create an unnamed event");
        let guard = OwnedKernelHandle::from_valid(raw).expect("event handle must be valid");
        assert!(!guard.raw().is_invalid());
        assert_eq!(**guard.as_owned(), raw);
        drop(guard);
    }

    #[test]
    fn owned_local_pwstr_handles_null_safely() {
        assert!(OwnedLocalPwstr::from_raw(windows::core::PWSTR::null()).is_none());
        let guard = OwnedLocalPwstr(windows::core::PWSTR::null());
        assert!(guard.to_string_lossy().is_empty());
        drop(guard);
    }

    #[test]
    fn query_thread_win32_start_address_succeeds_for_current_thread() {
        let current = unsafe { GetCurrentThread() };
        let addr = query_thread_win32_start_address(current);
        assert!(
            addr.is_some_and(|a| a != 0),
            "NtQueryInformationThread(GetCurrentThread()) must yield a non-zero start address"
        );
        assert_eq!(query_thread_win32_start_address(HANDLE::default()), None);
    }
}
