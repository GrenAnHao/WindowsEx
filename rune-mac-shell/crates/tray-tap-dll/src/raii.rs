//! Minimal local RAII guards for Win32 kernel, memory-mapping, GDI, module, and icon handles.
//!
//! All `OpenProcess` and `GetIconInfo` calls inside `tray-tap-dll` are strictly centralized here
//! so resource lifetimes are deterministic and comply with workspace `architecture_lints`.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU32, Ordering, fence};

use windows::Win32::Foundation::{CloseHandle, FreeLibrary, HANDLE, HMODULE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GetModuleHandleExW,
};
use windows::Win32::System::Memory::{
    FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
};
use windows::Win32::System::Threading::{
    CreateEventW, OpenEventW, OpenProcess, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, HICON, ICONINFO};
use windows::core::PCWSTR;

/// RAII wrapper for a Win32 kernel `HANDLE` closed via `CloseHandle` on drop.
pub struct OwnedHandle(HANDLE);

// SAFETY: Win32 kernel handles (process, event, file mapping, named pipe) are process-wide kernel
// objects safe to transfer across threads.
unsafe impl Send for OwnedHandle {}

impl OwnedHandle {
    /// Wraps a raw Win32 handle if it is neither null nor `INVALID_HANDLE_VALUE`.
    #[inline]
    pub fn from_raw(handle: HANDLE) -> Option<Self> {
        if handle.is_invalid() || handle.0.is_null() {
            None
        } else {
            Some(Self(handle))
        }
    }

    /// Returns the underlying raw `HANDLE`.
    #[inline]
    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
            self.0 = HANDLE::default();
        }
    }
}

/// Opens the host process with `PROCESS_SYNCHRONIZE` only so the Watchdog can detect normal exit
/// or `TerminateProcess` instantaneously via `WaitForMultipleObjects`.
pub fn open_host_process_sync(pid: u32) -> Option<OwnedHandle> {
    if pid == 0 {
        return None;
    }
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok()?;
    OwnedHandle::from_raw(raw)
}

/// Creates an anonymous manual-reset Win32 event initially in the non-signaled state.
pub fn create_manual_reset_event() -> Option<OwnedHandle> {
    let raw = unsafe { CreateEventW(None, true, false, None) }.ok()?;
    OwnedHandle::from_raw(raw)
}

/// Opens an existing named Win32 event with `SYNCHRONIZATION_SYNCHRONIZE` access.
///
/// `name_wide_nul` MUST contain a trailing NUL (`0u16`) code unit.
pub fn open_sync_event(name_wide_nul: &[u16]) -> Option<OwnedHandle> {
    if !name_wide_nul.ends_with(&[0]) {
        return None;
    }
    let raw = unsafe {
        OpenEventW(
            SYNCHRONIZATION_SYNCHRONIZE,
            false,
            PCWSTR(name_wide_nul.as_ptr()),
        )
    }
    .ok()?;
    OwnedHandle::from_raw(raw)
}

/// Opens an existing named file mapping with `FILE_MAP_READ` access.
///
/// `name_wide_nul` MUST contain a trailing NUL (`0u16`) code unit.
pub fn open_file_mapping_read(name_wide_nul: &[u16]) -> Option<OwnedHandle> {
    if !name_wide_nul.ends_with(&[0]) {
        return None;
    }
    let raw =
        unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(name_wide_nul.as_ptr())) }.ok()?;
    OwnedHandle::from_raw(raw)
}

/// RAII guard for a read-only view obtained via `MapViewOfFile(..., FILE_MAP_READ, ...)`.
pub struct OwnedMapView {
    addr: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

impl OwnedMapView {
    /// Maps the first `len` bytes of `mapping` read-only.
    pub fn map_read(mapping: &OwnedHandle, len: usize) -> Option<Self> {
        if len == 0 {
            return None;
        }
        let addr = unsafe { MapViewOfFile(mapping.raw(), FILE_MAP_READ, 0, 0, len) };
        if addr.Value.is_null() {
            None
        } else {
            Some(Self { addr, len })
        }
    }

    /// Loads an aligned little-endian `u32` atomically with `Acquire` ordering (falling back to
    /// bytewise `read_volatile` + `Acquire` fence if `offset` is unaligned).
    #[inline]
    pub fn read_atomic_u32_acquire(&self, offset: usize) -> Option<u32> {
        let end = offset.checked_add(4)?;
        if self.addr.Value.is_null() || self.len < end {
            return None;
        }
        let ptr = unsafe { (self.addr.Value as *const u8).add(offset) };
        if (ptr as usize).is_multiple_of(std::mem::align_of::<AtomicU32>()) {
            // SAFETY: `ptr` is 4-byte aligned and valid within the mapped view until drop.
            let val = unsafe { AtomicU32::from_ptr(ptr as *mut u32).load(Ordering::Acquire) };
            Some(u32::from_le(val))
        } else {
            let val = self.read_volatile_u32(offset)?;
            fence(Ordering::Acquire);
            Some(val)
        }
    }

    /// Reads an unaligned little-endian `u32` via bytewise `read_volatile` loads.
    #[inline]
    pub fn read_volatile_u32(&self, offset: usize) -> Option<u32> {
        let end = offset.checked_add(4)?;
        if self.addr.Value.is_null() || self.len < end {
            return None;
        }
        let src = unsafe { (self.addr.Value as *const u8).add(offset) };
        let mut buf = [0u8; 4];
        for (i, slot) in buf.iter_mut().enumerate() {
            // SAFETY: `offset + 4 <= self.len`, so `src.add(i)` is within the mapped view.
            *slot = unsafe { std::ptr::read_volatile(src.add(i)) };
        }
        Some(u32::from_le_bytes(buf))
    }

    /// Copies `dst.len()` bytes from the mapped view via `read_volatile` loads.
    pub fn read_volatile_bytes(&self, dst: &mut [u8]) -> bool {
        if self.addr.Value.is_null() || self.len < dst.len() {
            return false;
        }
        let src = self.addr.Value as *const u8;
        for (i, slot) in dst.iter_mut().enumerate() {
            // SAFETY: `dst.len() <= self.len`, so `src.add(i)` is within the mapped view.
            *slot = unsafe { std::ptr::read_volatile(src.add(i)) };
        }
        true
    }

    /// Captures a tear-free byte snapshot of a cross-process seqlock-guarded shared-memory block
    /// without ever forming an immutable `&[u8]` reference over concurrently mutable pages.
    pub fn read_seqlock_snapshot(
        &self,
        expected_magic: u32,
        seq_offset: usize,
        dst: &mut [u8],
    ) -> bool {
        if self.addr.Value.is_null() || self.len < dst.len() {
            return false;
        }
        for _ in 0..8 {
            let Some(seq1) = self.read_atomic_u32_acquire(seq_offset) else {
                return false;
            };
            if (seq1 & 1) != 0 {
                std::hint::spin_loop();
                continue;
            }
            let Some(magic1) = self.read_atomic_u32_acquire(0) else {
                return false;
            };
            if magic1 != expected_magic {
                std::hint::spin_loop();
                continue;
            }
            if !self.read_volatile_bytes(dst) {
                return false;
            }
            fence(Ordering::Acquire);
            let Some(magic2) = self.read_atomic_u32_acquire(0) else {
                return false;
            };
            let Some(seq2) = self.read_atomic_u32_acquire(seq_offset) else {
                return false;
            };
            if magic2 == expected_magic && seq1 == seq2 && (seq2 & 1) == 0 {
                return true;
            }
            std::hint::spin_loop();
        }
        false
    }
}

impl Drop for OwnedMapView {
    fn drop(&mut self) {
        if !self.addr.Value.is_null() {
            unsafe {
                let _ = UnmapViewOfFile(self.addr);
            }
            self.addr = MEMORY_MAPPED_VIEW_ADDRESS::default();
        }
    }
}

/// RAII guard for a memory device context (`CreateCompatibleDC` / `DeleteDC`).
pub struct OwnedDc(HDC);

impl OwnedDc {
    /// Creates a memory DC compatible with the current screen.
    pub fn create_compatible_screen() -> Option<Self> {
        let hdc = unsafe { CreateCompatibleDC(None) };
        if hdc.0.is_null() {
            None
        } else {
            Some(Self(hdc))
        }
    }

    /// Returns the underlying `HDC`.
    #[inline]
    pub fn raw(&self) -> HDC {
        self.0
    }
}

impl Drop for OwnedDc {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
            self.0 = HDC::default();
        }
    }
}

/// RAII guard for an owned GDI `HBITMAP` (`DeleteObject`).
pub struct OwnedBitmap(HBITMAP);

impl OwnedBitmap {
    /// Wraps `hbm` if non-null.
    #[inline]
    pub fn from_raw(hbm: HBITMAP) -> Option<Self> {
        if hbm.0.is_null() {
            None
        } else {
            Some(Self(hbm))
        }
    }

    /// Returns the underlying `HBITMAP`.
    #[inline]
    pub fn raw(&self) -> HBITMAP {
        self.0
    }
}

impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
            self.0 = HBITMAP::default();
        }
    }
}

/// RAII guard restoring the previously selected GDI object into an [`OwnedDc`] on drop.
pub struct SelectedObject<'a> {
    hdc: HDC,
    prev: HGDIOBJ,
    _dc: PhantomData<&'a OwnedDc>,
}

impl<'a> SelectedObject<'a> {
    /// Selects `obj` into `dc` and restores the prior selection unconditionally on drop.
    #[inline]
    pub fn select(dc: &'a OwnedDc, obj: HGDIOBJ) -> Self {
        let prev = unsafe { SelectObject(dc.raw(), obj) };
        Self {
            hdc: dc.raw(),
            prev,
            _dc: PhantomData,
        }
    }
}

impl Drop for SelectedObject<'_> {
    fn drop(&mut self) {
        if !self.hdc.0.is_null() && !self.prev.0.is_null() {
            unsafe {
                let _ = SelectObject(self.hdc, self.prev);
            }
            self.prev = HGDIOBJ::default();
        }
    }
}

/// RAII guard around `GetIconInfo(hicon)` guaranteeing that both newly allocated bitmaps
/// (`hbmColor` and `hbmMask`) are freed via `DeleteObject`, while NEVER touching `hicon` itself.
pub struct OwnedIconInfo {
    pub color: Option<OwnedBitmap>,
    pub mask: Option<OwnedBitmap>,
}

impl OwnedIconInfo {
    /// Queries bitmap metadata for `hicon` under RAII bitmap guards. Does NOT destroy `hicon`.
    pub fn from_hicon(hicon: HICON) -> Option<Self> {
        if hicon.0.is_null() {
            return None;
        }
        let mut info = ICONINFO::default();
        unsafe { GetIconInfo(hicon, &mut info) }.ok()?;
        Some(Self {
            color: OwnedBitmap::from_raw(info.hbmColor),
            mask: OwnedBitmap::from_raw(info.hbmMask),
        })
    }
}

/// RAII reference-counted hold on our own DLL module acquired via
/// `GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS)` (never `PIN`, so the Watchdog
/// can cleanly release this final reference via `FreeLibraryAndExitThread`).
pub struct OwnedModuleRef(HMODULE);

// SAFETY: `HMODULE` represents a process-wide loaded image handle safe to hand off to the
// Watchdog thread for `FreeLibraryAndExitThread`.
unsafe impl Send for OwnedModuleRef {}

impl OwnedModuleRef {
    /// Increments the module reference count for the image containing `addr`.
    pub fn acquire_from_address(addr: *const c_void) -> Option<Self> {
        if addr.is_null() {
            return None;
        }
        let mut hmod = HMODULE::default();
        unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                PCWSTR(addr as *const u16),
                &mut hmod,
            )
        }
        .ok()?;
        if hmod.0.is_null() {
            None
        } else {
            Some(Self(hmod))
        }
    }

    /// Consumes this guard without calling `FreeLibrary`, transferring the +1 reference directly
    /// to `FreeLibraryAndExitThread`.
    #[inline]
    pub fn into_raw(mut self) -> HMODULE {
        let raw = self.0;
        self.0 = HMODULE::default();
        raw
    }
}

impl Drop for OwnedModuleRef {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = FreeLibrary(self.0);
            }
            self.0 = HMODULE::default();
        }
    }
}
