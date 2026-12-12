//! RAII wrappers for Win32 GDI, USER, Registry, Process, and Remote Memory handles,
//! plus lightweight `GetGuiResources` process handle telemetry.

use std::ffi::{CStr, c_void};
use std::marker::PhantomData;
use std::mem::size_of;
use std::path::Path;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_NOT_ALL_ASSIGNED, FreeLibrary, GENERIC_READ, GENERIC_WRITE, GetLastError,
    GlobalFree, HANDLE, HGLOBAL, HLOCAL, HMODULE, HWND, LUID, LocalFree, WAIT_OBJECT_0,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
    SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION,
    TOKEN_PRIVILEGES, TOKEN_QUERY, TokenElevation,
};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateCompatibleDC, CreateRectRgn, DeleteDC, DeleteObject, GetDC, HBITMAP, HDC,
    HGDIOBJ, RGN_OR, ReleaseDC, SelectObject, SetWindowRgn,
};
use windows::Win32::NetworkManagement::WiFi::{WlanCloseHandle, WlanFreeMemory};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FindCloseChangeNotification,
    FindFirstChangeNotificationW, FindNextChangeNotification, OPEN_EXISTING,
};
use windows::Win32::System::Com::{CoTaskMemFree, STGMEDIUM};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx,
};
use windows::Win32::System::Ole::ReleaseStgMedium;
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SERVER_HANDLE, WTS_PROCESS_INFOW, WTSEnumerateProcessesW, WTSFreeMemory,
};
use windows::Win32::System::Threading::{
    GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetCurrentProcessId, GetGuiResources,
    GetProcessHandleCount, GetProcessIdOfThread, OpenProcess, OpenProcessToken, OpenThread,
    PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_LIMITED_INFORMATION, THREAD_QUERY_LIMITED_INFORMATION,
    WaitForSingleObject,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::ILFree;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, GetWindowThreadProcessId, HICON, ICONINFO,
};
use windows::core::{HSTRING, PCSTR, PCWSTR, PWSTR, w};

use crate::{Result, ShellWin32Error};

/// RAII wrapper around `GetIconInfo(hicon, ...)` guaranteeing both `hbmColor` and `hbmMask`
/// `HBITMAP` handles are unconditionally freed via `DeleteObject` when dropped.
pub struct OwnedIconInfo {
    pub color: OwnedHBitmap,
    pub mask: OwnedHBitmap,
    pub f_icon: bool,
    pub x_hotspot: u32,
    pub y_hotspot: u32,
}

impl OwnedIconInfo {
    /// Captures bitmap handles for `hicon` under RAII `OwnedHBitmap` guards.
    pub fn from_hicon(hicon: HICON) -> Result<Self> {
        let mut info = ICONINFO::default();
        unsafe { GetIconInfo(hicon, &mut info) }
            .map_err(|e| ShellWin32Error::win32("GetIconInfo", e))?;
        Ok(Self {
            color: OwnedHBitmap(info.hbmColor),
            mask: OwnedHBitmap(info.hbmMask),
            f_icon: info.fIcon.as_bool(),
            x_hotspot: info.xHotspot,
            y_hotspot: info.yHotspot,
        })
    }
}

/// RAII wrapper for a Win32 `HBITMAP` ensuring `DeleteObject` is unconditionally called on drop.
pub struct OwnedHBitmap(pub HBITMAP);

impl Drop for OwnedHBitmap {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

/// Applies an optional union of physical client-space rectangles as the window's `HRGN` hit/paint
/// region (`SetWindowRgn`), or clears the region cleanly when `rects_px` is `None` or empty.
pub fn apply_window_rect_region(hwnd_raw: isize, rects_px: Option<&[(i32, i32, i32, i32)]>) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    let Some(rects) = rects_px.filter(|r| !r.is_empty()) else {
        unsafe {
            let _ = SetWindowRgn(hwnd, None, false);
        }
        return;
    };
    let mut iter = rects.iter();
    let Some(&(l0, t0, r0, b0)) = iter.next() else {
        return;
    };
    let acc = unsafe { CreateRectRgn(l0, t0, r0.max(l0 + 1), b0.max(t0 + 1)) };
    if acc.is_invalid() || acc.0.is_null() {
        return;
    }
    for &(l, t, r, b) in iter {
        let next = unsafe { CreateRectRgn(l, t, r.max(l + 1), b.max(t + 1)) };
        if !next.is_invalid() && !next.0.is_null() {
            unsafe {
                let _ = CombineRgn(Some(acc), Some(acc), Some(next), RGN_OR);
                let _ = DeleteObject(HGDIOBJ(next.0));
            }
        }
    }
    // Windows owns `acc` upon non-zero `SetWindowRgn`; free only when rejected.
    let ok = unsafe { SetWindowRgn(hwnd, Some(acc), false) };
    if ok == 0 {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(acc.0));
        }
    }
}

/// RAII wrapper for an owned Win32 `HICON` ensuring `DestroyIcon` is unconditionally called on drop.
pub struct OwnedHIcon(pub HICON);

impl Drop for OwnedHIcon {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

/// RAII wrapper for a screen `HDC` acquired via `GetDC(None)`, calling `ReleaseDC` on drop.
pub struct OwnedScreenDc(pub HDC);

impl OwnedScreenDc {
    /// Acquires the screen device context (`GetDC(None)`).
    pub fn acquire() -> Result<Self> {
        let hdc = unsafe { GetDC(None) };
        if hdc.0.is_null() {
            Err(ShellWin32Error::InvalidState(
                "GetDC(None) returned null".into(),
            ))
        } else {
            Ok(Self(hdc))
        }
    }
}

impl Drop for OwnedScreenDc {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = ReleaseDC(None, self.0);
            }
        }
    }
}

/// RAII wrapper for a memory `HDC` created via `CreateCompatibleDC`, calling `DeleteDC` on drop.
#[allow(dead_code)]
pub struct OwnedCompatDc(pub HDC);

#[allow(dead_code)]
impl OwnedCompatDc {
    /// Creates a memory device context compatible with `hdc`.
    pub fn create_compatible(hdc: Option<HDC>) -> Result<Self> {
        let mem = unsafe { CreateCompatibleDC(hdc) };
        if mem.0.is_null() {
            Err(ShellWin32Error::InvalidState(
                "CreateCompatibleDC returned null".into(),
            ))
        } else {
            Ok(Self(mem))
        }
    }
}

impl Drop for OwnedCompatDc {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

/// RAII wrapper for a Win32 kernel `HANDLE` ensuring `CloseHandle` is called on drop.
pub struct OwnedHandle(pub HANDLE);

impl OwnedHandle {
    /// Wraps `handle` if non-null and not `INVALID_HANDLE_VALUE`.
    #[inline]
    pub fn from_raw(handle: HANDLE) -> Option<Self> {
        if handle.is_invalid() || handle.0.is_null() {
            None
        } else {
            Some(Self(handle))
        }
    }

    /// Opens process `pid` with `access` rights, wrapping the resulting `HANDLE` in an
    /// `OwnedHandle` so it is unconditionally closed on drop.
    pub fn open_process(
        access: PROCESS_ACCESS_RIGHTS,
        inherit_handle: bool,
        pid: u32,
    ) -> Result<Self> {
        let raw = unsafe { OpenProcess(access, inherit_handle, pid) }
            .map_err(|e| ShellWin32Error::win32("OpenProcess", e))?;
        Self::from_raw(raw).ok_or_else(|| {
            ShellWin32Error::InvalidState("OpenProcess returned invalid handle".into())
        })
    }

    /// Consumes this guard without calling `CloseHandle`, returning the raw `HANDLE`.
    #[inline]
    pub fn into_raw(mut self) -> HANDLE {
        let h = self.0;
        self.0 = HANDLE::default();
        h
    }

    /// Resolves the owning PID of Win32 thread `tid` (`OpenThread` + `GetProcessIdOfThread`) under
    /// an RAII handle guard, returning `0` if the thread has already exited or is inaccessible.
    pub fn query_pid_from_tid(tid: u32) -> u32 {
        if tid == 0 {
            return 0;
        }
        let Ok(raw) = (unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, tid) }) else {
            return 0;
        };
        let Some(guard) = Self::from_raw(raw) else {
            return 0;
        };
        unsafe { GetProcessIdOfThread(guard.0) }
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// RAII guard restoring a previously selected GDI object into an `HDC` on drop
/// (`SelectObject(hdc, prev)`), guaranteeing bitmaps/brushes are deselected before `DeleteObject`.
pub struct SelectedGdiObject<'a> {
    hdc: HDC,
    prev: HGDIOBJ,
    _dc_lifetime: PhantomData<&'a ()>,
}

impl<'a> SelectedGdiObject<'a> {
    /// Selects `obj` into `dc` and restores the previous GDI object unconditionally on drop.
    #[inline]
    pub fn select(dc: &'a OwnedCompatDc, obj: HGDIOBJ) -> Self {
        let prev = unsafe { SelectObject(dc.0, obj) };
        Self {
            hdc: dc.0,
            prev,
            _dc_lifetime: PhantomData,
        }
    }

    /// Selects `obj` into a raw `hdc` and restores the previous GDI object unconditionally on drop.
    ///
    /// # Safety
    /// `hdc` must remain valid for the lifetime `'a` of the returned guard.
    #[inline]
    pub unsafe fn select_raw(hdc: HDC, obj: HGDIOBJ) -> Self {
        let prev = unsafe { SelectObject(hdc, obj) };
        Self {
            hdc,
            prev,
            _dc_lifetime: PhantomData,
        }
    }
}

impl Drop for SelectedGdiObject<'_> {
    fn drop(&mut self) {
        if !self.hdc.0.is_null() && !self.prev.0.is_null() {
            unsafe {
                let _ = SelectObject(self.hdc, self.prev);
            }
            self.prev = HGDIOBJ::default();
        }
    }
}

/// RAII wrapper for a COM-allocated UTF-16 `PWSTR` freed via `CoTaskMemFree` on drop
/// (e.g., returned by `SHGetKnownFolderPath` or `IShellItem::GetDisplayName`).
pub struct OwnedCoTaskMemPwstr(pub PWSTR);

impl OwnedCoTaskMemPwstr {
    /// Wraps `ptr` if non-null.
    #[inline]
    pub fn from_raw(ptr: PWSTR) -> Option<Self> {
        (!ptr.0.is_null()).then_some(Self(ptr))
    }

    /// Decodes the NUL-terminated UTF-16 string into a `String` (empty if null).
    #[inline]
    pub fn to_string_lossy(&self) -> String {
        if self.0.0.is_null() {
            return String::new();
        }
        unsafe { crate::pcwstr_to_string(PCWSTR(self.0.0)) }
    }
}

impl Drop for OwnedCoTaskMemPwstr {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                CoTaskMemFree(Some(self.0.0 as *const c_void));
            }
            self.0 = PWSTR::null();
        }
    }
}

/// RAII wrapper for a typed COM-allocated pointer freed via `CoTaskMemFree` on drop
/// (e.g., `ITEMIDLIST` returned by `SHParseDisplayName` or `SHGetSpecialFolderLocation`).
pub struct OwnedCoTaskMemPtr<T>(pub *mut T);

impl<T> OwnedCoTaskMemPtr<T> {
    /// Wraps `ptr` if non-null.
    #[inline]
    pub fn from_raw(ptr: *mut T) -> Option<Self> {
        (!ptr.is_null()).then_some(Self(ptr))
    }

    /// Returns a const pointer to the inner allocation.
    #[inline]
    pub fn as_ptr(&self) -> *const T {
        self.0 as *const T
    }
}

impl<T> Drop for OwnedCoTaskMemPtr<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CoTaskMemFree(Some(self.0 as *const c_void));
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

/// RAII wrapper for a Shell `ITEMIDLIST` (PIDL) created via `ILCreateFromPathW`, freed via `ILFree`.
pub struct OwnedPidl(pub *mut ITEMIDLIST);

impl OwnedPidl {
    /// Wraps `ptr` if non-null.
    #[inline]
    pub fn from_raw(ptr: *mut ITEMIDLIST) -> Option<Self> {
        (!ptr.is_null()).then_some(Self(ptr))
    }

    /// Returns a const `ITEMIDLIST` pointer for Shell APIs.
    #[inline]
    pub fn as_ptr(&self) -> *const ITEMIDLIST {
        self.0 as *const ITEMIDLIST
    }
}

impl Drop for OwnedPidl {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                ILFree(Some(self.0 as *const ITEMIDLIST));
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

/// RAII wrapper for a `LocalAlloc`-backed UTF-16 `PWSTR` freed via `LocalFree` on drop
/// (e.g., returned by `GetThreadDescription` or `FormatMessageW`).
pub struct OwnedLocalPwstr(pub PWSTR);

impl OwnedLocalPwstr {
    /// Wraps `ptr` if non-null.
    #[inline]
    pub fn from_raw(ptr: PWSTR) -> Option<Self> {
        (!ptr.0.is_null()).then_some(Self(ptr))
    }

    /// Decodes the NUL-terminated UTF-16 string into a `String` (empty if null).
    #[inline]
    pub fn to_string_lossy(&self) -> String {
        if self.0.0.is_null() {
            return String::new();
        }
        unsafe { crate::pcwstr_to_string(PCWSTR(self.0.0)) }
    }
}

impl Drop for OwnedLocalPwstr {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0.0 as *mut c_void)));
            }
            self.0 = PWSTR::null();
        }
    }
}

/// RAII wrapper for an OLE `STGMEDIUM` ensuring `ReleaseStgMedium` runs on scope exit or unwind.
pub struct OwnedStgMedium(pub STGMEDIUM);

impl OwnedStgMedium {
    /// Creates an empty `OwnedStgMedium`.
    #[inline]
    pub fn empty() -> Self {
        Self(STGMEDIUM::default())
    }

    /// Transfers ownership out without calling `ReleaseStgMedium` (e.g. after `IDataObject::SetData`
    /// succeeds with `fRelease = TRUE`).
    #[inline]
    pub fn defuse(&mut self) {
        self.0 = STGMEDIUM::default();
    }
}

impl Drop for OwnedStgMedium {
    fn drop(&mut self) {
        if self.0.tymed != 0 {
            unsafe {
                ReleaseStgMedium(&mut self.0);
            }
            self.0 = STGMEDIUM::default();
        }
    }
}

/// RAII wrapper for a Win32 `HGLOBAL` allocated via `GlobalAlloc`, calling `GlobalFree` on drop
/// unless ownership is transferred (e.g., to the system clipboard via `SetClipboardData`) using
/// [`Self::defuse`].
pub struct OwnedHGlobal(pub Option<HGLOBAL>);

impl OwnedHGlobal {
    /// Wraps an allocated `HGLOBAL`.
    #[inline]
    pub fn new(handle: HGLOBAL) -> Self {
        if handle.0.is_null() {
            Self(None)
        } else {
            Self(Some(handle))
        }
    }

    /// Returns the underlying `HGLOBAL` handle (or null if defused).
    #[inline]
    pub fn handle(&self) -> HGLOBAL {
        self.0.unwrap_or_default()
    }

    /// Releases ownership without calling `GlobalFree` (e.g. after `SetClipboardData` succeeds).
    #[inline]
    pub fn defuse(&mut self) -> Option<HGLOBAL> {
        self.0.take()
    }
}

impl Drop for OwnedHGlobal {
    fn drop(&mut self) {
        if let Some(h) = self.0.take()
            && !h.0.is_null()
        {
            unsafe {
                let _ = GlobalFree(Some(h));
            }
        }
    }
}

/// RAII wrapper for remote process memory allocated with `VirtualAllocEx(..., MEM_COMMIT | MEM_RESERVE)`,
/// ensuring `VirtualFreeEx(..., 0, MEM_RELEASE)` is called on drop.
///
/// When stored alongside an [`OwnedHandle`] for `process`, declare this field **before**
/// `OwnedHandle` so `VirtualFreeEx` always runs while the process handle is still open.
pub struct RemoteAllocGuard {
    pub process: HANDLE,
    pub ptr: *mut c_void,
}

impl RemoteAllocGuard {
    /// Allocates `size` bytes of `PAGE_READWRITE` memory inside `process`.
    pub fn alloc(process: HANDLE, size: usize) -> Option<Self> {
        let ptr = unsafe {
            VirtualAllocEx(
                process,
                None,
                size,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            )
        };
        if ptr.is_null() {
            None
        } else {
            Some(Self { process, ptr })
        }
    }
}

impl Drop for RemoteAllocGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() && !self.process.is_invalid() && !self.process.0.is_null() {
            unsafe {
                let _ = VirtualFreeEx(self.process, self.ptr, 0, MEM_RELEASE);
            }
            self.ptr = std::ptr::null_mut();
        }
    }
}

/// Queries live `(GDI_OBJECTS, USER_OBJECTS)` handle counts for the current process via
/// `GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS | GR_USEROBJECTS)`.
#[inline]
pub fn get_gui_resource_counts() -> (u32, u32) {
    unsafe {
        let proc_h = GetCurrentProcess();
        let gdi = GetGuiResources(proc_h, GR_GDIOBJECTS);
        let user = GetGuiResources(proc_h, GR_USEROBJECTS);
        (gdi, user)
    }
}

/// Snapshot of process handle and memory counters (`GetGuiResources`, `GetProcessHandleCount`,
/// `K32GetProcessMemoryInfo`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProcessResourceSnapshot {
    pub gdi_objects: u32,
    pub user_objects: u32,
    pub kernel_handles: u32,
    pub working_set_bytes: u64,
    pub private_bytes: u64,
}

/// Queries the current process's open NT kernel handle count via `GetProcessHandleCount`.
#[inline]
pub fn get_process_handle_count() -> u32 {
    let mut count = 0u32;
    unsafe {
        let _ = GetProcessHandleCount(GetCurrentProcess(), &mut count);
    }
    count
}

/// Queries `(working_set_bytes, private_usage_bytes)` for the current process via
/// `K32GetProcessMemoryInfo(PROCESS_MEMORY_COUNTERS_EX)`.
#[inline]
pub fn get_process_memory_bytes() -> (u64, u64) {
    let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            pmc.cb,
        )
    };
    if ok.as_bool() {
        (pmc.WorkingSetSize as u64, pmc.PrivateUsage as u64)
    } else {
        (0, 0)
    }
}

/// Queries a unified [`ProcessResourceSnapshot`] for watchdog diagnostics and leak soak tests.
#[inline]
pub fn get_process_resource_snapshot() -> ProcessResourceSnapshot {
    let (gdi_objects, user_objects) = get_gui_resource_counts();
    let kernel_handles = get_process_handle_count();
    let (working_set_bytes, private_bytes) = get_process_memory_bytes();
    ProcessResourceSnapshot {
        gdi_objects,
        user_objects,
        kernel_handles,
        working_set_bytes,
        private_bytes,
    }
}

/// RAII wrapper around a dynamically loaded Win32 DLL (`LoadLibraryW` / `FreeLibrary`).
pub struct OwnedLibrary(pub HMODULE);

// SAFETY: `HMODULE` handles from `LoadLibraryW` are process-wide and safe to share/send across threads.
unsafe impl Send for OwnedLibrary {}
unsafe impl Sync for OwnedLibrary {}

impl OwnedLibrary {
    /// Loads a Win32 DLL by filename or path using `LoadLibraryW`.
    pub fn load(name: &str) -> Option<Self> {
        let wide = HSTRING::from(name);
        let hmod = unsafe { LoadLibraryW(&wide) }.ok()?;
        if hmod.is_invalid() || hmod.0.is_null() {
            None
        } else {
            Some(Self(hmod))
        }
    }

    /// Resolves an exported symbol address by ASCII NUL-terminated name (`GetProcAddress`).
    pub fn proc_address(&self, symbol: &CStr) -> Option<*const c_void> {
        let fp = unsafe { GetProcAddress(self.0, PCSTR(symbol.as_ptr() as *const u8)) }?;
        Some(fp as *const c_void)
    }
}

impl Drop for OwnedLibrary {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = FreeLibrary(self.0);
            }
        }
    }
}

/// RAII wrapper around a Native Wifi client handle (`WlanOpenHandle` / `WlanCloseHandle`).
pub struct OwnedWlanHandle(pub HANDLE);

// SAFETY: `Wlanapi` client handles are process-scoped RPC session handles safe across threads when
// access is serialized via a `Mutex`.
unsafe impl Send for OwnedWlanHandle {}

impl Drop for OwnedWlanHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = WlanCloseHandle(self.0, None);
            }
        }
    }
}

/// RAII wrapper for memory buffers allocated by Native Wifi APIs (`WlanFreeMemory`).
pub struct WlanMemoryGuard<T>(pub *mut T);

impl<T> Drop for WlanMemoryGuard<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WlanFreeMemory(self.0 as *mut c_void);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

/// Opens a file or reparse point (such as a `WindowsApps` `AppExecLink` alias) with zero
/// data-access rights so `FSCTL_GET_REPARSE_POINT` succeeds without admin elevation.
pub fn open_reparse_point_handle(path: &Path) -> Option<OwnedHandle> {
    let wide = HSTRING::from(path.as_os_str());
    let raw = unsafe {
        CreateFileW(
            &wide,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .ok()?;
    OwnedHandle::from_raw(raw)
}

/// Opens the built-in LCD backlight control device (`\\.\LCD`) for `IOCTL_VIDEO_*_DISPLAY_BRIGHTNESS`.
pub fn open_lcd_device_handle() -> Option<OwnedHandle> {
    let raw = unsafe {
        CreateFileW(
            w!(r"\\.\LCD"),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        )
    }
    .ok()?;
    OwnedHandle::from_raw(raw)
}

/// Non-blocking RAII Win32 directory change watcher (`FindFirstChangeNotificationW`).
///
/// Checking [`Self::take_changed`] performs only a `WaitForSingleObject(handle, 0)` kernel object
/// signal test — producing **zero** file-system IRPs (`I/O Read = 0`, `I/O Other = 0`) while the
/// watched directory is idle.
pub struct DirChangeWatcher {
    handle: HANDLE,
}

// SAFETY: Win32 change notification handles are process-global kernel wait objects that may be
// waited on, re-armed, and closed from any thread when externally synchronized (e.g. via `Mutex`).
unsafe impl Send for DirChangeWatcher {}

impl DirChangeWatcher {
    /// Starts watching `dir` (non-recursive) for file writes, size changes, and renames/creates.
    pub fn new(dir: &Path) -> Option<Self> {
        let wide = HSTRING::from(dir.as_os_str());
        let filter =
            FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_FILE_NAME;
        let raw = unsafe { FindFirstChangeNotificationW(&wide, false, filter) }.ok()?;
        if raw.is_invalid() || raw.0.is_null() {
            return None;
        }
        Some(Self { handle: raw })
    }

    /// Returns `true` if at least one change occurred since the previous check, and re-arms the
    /// watcher for subsequent changes. Returns `false` with zero filesystem I/O when idle.
    pub fn take_changed(&mut self) -> bool {
        if self.handle.is_invalid() || self.handle.0.is_null() {
            return false;
        }
        let mut changed = false;
        // Drain coalesced bursts (capped to avoid spinning on an actively written directory).
        for _ in 0..8 {
            if unsafe { WaitForSingleObject(self.handle, 0) } != WAIT_OBJECT_0 {
                break;
            }
            changed = true;
            if unsafe { FindNextChangeNotification(self.handle) }.is_err() {
                break;
            }
        }
        changed
    }
}

impl Drop for DirChangeWatcher {
    fn drop(&mut self) {
        if !self.handle.is_invalid() && !self.handle.0.is_null() {
            unsafe {
                let _ = FindCloseChangeNotification(self.handle);
            }
            self.handle = HANDLE::default();
        }
    }
}

/// Process entry enumerated via `WTSEnumerateProcessesW(WTS_CURRENT_SERVER_HANDLE)` without
/// calling `OpenProcess`, preserving accurate `SessionId` and image filename even for elevated or
/// PPL/protected processes where `ProcessIdToSessionId` can fail with `ERROR_ACCESS_DENIED`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WtsProcessEntry {
    pub session_id: u32,
    pub pid: u32,
    pub exe_name_lower: String,
}

/// RAII guard for memory returned by `WTSEnumerateProcessesW`, guaranteeing `WTSFreeMemory` runs
/// unconditionally on scope exit or panic unwind.
struct WtsMemoryGuard {
    ptr: *mut c_void,
}

impl Drop for WtsMemoryGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { WTSFreeMemory(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

/// Enumerates all running processes across sessions via `WTSEnumerateProcessesW` under an RAII
/// `WTSFreeMemory` guard (zero `OpenProcess` calls). Returns `None` if the Terminal Services RPC
/// endpoint is unavailable so callers can fall back to ToolHelp.
pub fn enumerate_wts_processes() -> Option<Vec<WtsProcessEntry>> {
    let mut raw_ptr: *mut WTS_PROCESS_INFOW = std::ptr::null_mut();
    let mut count: u32 = 0;
    // `WTS_CURRENT_SERVER_HANDLE == NULL`, `Reserved == 0`, `Version == 1`.
    let res = unsafe {
        WTSEnumerateProcessesW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            0,
            1,
            &mut raw_ptr,
            &mut count,
        )
    };
    let _guard = WtsMemoryGuard {
        ptr: raw_ptr as *mut c_void,
    };
    if res.is_err() {
        return None;
    }
    if raw_ptr.is_null() || count == 0 {
        return Some(Vec::new());
    }
    let slice = unsafe { std::slice::from_raw_parts(raw_ptr, count as usize) };
    let mut out = Vec::with_capacity(slice.len());
    for info in slice {
        let exe_name_lower = if info.pProcessName.0.is_null() {
            String::new()
        } else {
            unsafe { crate::pcwstr_to_string(PCWSTR(info.pProcessName.0)) }
                .trim()
                .to_ascii_lowercase()
        };
        out.push(WtsProcessEntry {
            session_id: info.SessionId,
            pid: info.ProcessId,
            exe_name_lower,
        });
    }
    Some(out)
}

/// Returns `true` when the current process runs with an elevated (High-IL) primary token.
///
/// Used before spawning new external application instances so an elevated shell delegates launch
/// back to the Medium-IL desktop shell (`explorer.exe`) rather than elevating child apps.
pub fn is_current_process_elevated() -> bool {
    static ELEVATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ELEVATED.get_or_init(|| {
        let mut raw_token = HANDLE::default();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) }.is_err() {
            return false;
        }
        let Some(token) = OwnedHandle::from_raw(raw_token) else {
            return false;
        };
        let mut elevation = TOKEN_ELEVATION::default();
        let mut return_len: u32 = 0;
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenElevation,
                Some((&mut elevation as *mut TOKEN_ELEVATION).cast::<c_void>()),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut return_len,
            )
        }
        .is_ok();
        ok && elevation.TokenIsElevated != 0
    })
}

/// Returns `true` when `hwnd_raw` belongs to another process running at higher privilege/UIPI
/// boundary than the current process (where cross-process `ShowWindow` / `SetWindowLongPtrW` /
/// `DwmSetWindowAttribute` calls fail with `ERROR_ACCESS_DENIED`).
pub fn is_window_uipi_elevated(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 || is_current_process_elevated() {
        return false;
    }
    let mut pid: u32 = 0;
    // SAFETY: `GetWindowThreadProcessId` writes the owning PID to a stack `u32`.
    unsafe {
        let _ = GetWindowThreadProcessId(HWND(hwnd_raw as *mut c_void), Some(&mut pid));
    }
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return false;
    }
    let Ok(proc_handle) = OwnedHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
    else {
        // `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` fails with `ERROR_ACCESS_DENIED` when
        // the target process runs under a higher/protected security context.
        return true;
    };
    let mut raw_token = HANDLE::default();
    if unsafe { OpenProcessToken(proc_handle.0, TOKEN_QUERY, &mut raw_token) }.is_err() {
        return true;
    }
    let Some(token) = OwnedHandle::from_raw(raw_token) else {
        return true;
    };
    let mut elevation = TOKEN_ELEVATION::default();
    let mut return_len: u32 = 0;
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast::<c_void>()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut return_len,
        )
    }
    .is_ok();
    !ok || elevation.TokenIsElevated != 0
}

/// Enables `SE_SHUTDOWN_NAME` on the current process's primary access token under an RAII
/// [`OwnedHandle`] guard so `ExitWindowsEx(EWX_REBOOT | EWX_SHUTDOWN | EWX_POWEROFF, ...)`
/// succeeds cleanly.
pub(crate) fn enable_current_process_shutdown_privilege() -> Result<()> {
    let mut raw_token = HANDLE::default();
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut raw_token,
        )
    }
    .map_err(|e| ShellWin32Error::win32("OpenProcessToken(SE_SHUTDOWN_NAME)", e))?;
    let token = OwnedHandle::from_raw(raw_token).ok_or_else(|| {
        ShellWin32Error::InvalidState("OpenProcessToken returned invalid handle".into())
    })?;

    let mut luid = LUID::default();
    unsafe { LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut luid) }
        .map_err(|e| ShellWin32Error::win32("LookupPrivilegeValueW(SE_SHUTDOWN_NAME)", e))?;

    let tp = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    unsafe { AdjustTokenPrivileges(token.0, false, Some(&tp), 0, None, None) }
        .map_err(|e| ShellWin32Error::win32("AdjustTokenPrivileges(SE_SHUTDOWN_NAME)", e))?;
    let last_err = unsafe { GetLastError() };
    if last_err == ERROR_NOT_ALL_ASSIGNED {
        return Err(ShellWin32Error::InvalidState(
            "SE_SHUTDOWN_NAME privilege was not assigned to the current token".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) static PROCESS_GUI_SINGLETON_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::dock_store::extract_recycle_bin_icon;
    use crate::icons::{DOCK_ICON_SIZE, extract_icon_from_hwnd, extract_icon_from_path};
    use crate::tray::enumerate_toolbar_tray_icons;
    use crate::window_tracker::{
        DockDodgeContext, ScreenRectPx, enumerate_taskbar_windows, get_foreground_info,
        query_should_dodge_windows,
    };

    #[test]
    fn gdi_handles_zero_leak_across_200_refresh_decode_and_enum_cycles() {
        let _serial = PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let notepad = Path::new(r"C:\Windows\System32\notepad.exe");
        assert!(notepad.exists(), "notepad.exe required for live icon test");

        // Create a dummy hidden window with a standard class icon to exercise `extract_icon_from_hwnd`
        // (`WM_GETICON` / `GetClassLongPtrW` -> `GetIconInfo` -> `hbmColor` + `hbmMask` RAII drop).
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HICON, ICON_BIG, IDI_APPLICATION, LoadIconW,
            SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_SETICON, WS_EX_TOOLWINDOW,
            WS_POPUP,
        };
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::core::w;

        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let test_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("shell-win32-gdi-leak-test"),
                WS_POPUP,
                0,
                0,
                16,
                16,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW")
        };
        if let Ok(app_icon) = unsafe { LoadIconW(None, IDI_APPLICATION) } {
            let mut res = 0usize;
            let _ = unsafe {
                SendMessageTimeoutW(
                    test_hwnd,
                    WM_SETICON,
                    WPARAM(ICON_BIG as usize),
                    LPARAM(app_icon.0 as isize),
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    80,
                    Some(&mut res),
                )
            };
        }
        let test_hwnd_raw = test_hwnd.0 as isize;

        let dodge_ctx = DockDodgeContext {
            monitor_rc: ScreenRectPx::new(0, 0, 1920, 1080),
            menubar_height_phys: 28,
            dock_resting_x_range: (600, 1320),
            dock_resting_bar_height_phys: 70,
        };

        let run_one_cycle = || {
            let _tray = enumerate_toolbar_tray_icons();
            let _app_ic = extract_icon_from_path(notepad, DOCK_ICON_SIZE).expect("notepad icon");
            let _hwnd_ic = extract_icon_from_hwnd(test_hwnd_raw);
            let _rb_empty = extract_recycle_bin_icon(true);
            let _rb_full = extract_recycle_bin_icon(false);
            let _wins = enumerate_taskbar_windows();
            let _fg = get_foreground_info();
            let _dodge = query_should_dodge_windows(&dodge_ctx, &[test_hwnd_raw]);
            let _ = HICON::default();
        };

        // Warm up one-time OS/COM/Shell/ImageList shared caches before taking baseline.
        for _ in 0..12 {
            run_one_cycle();
        }

        let (gdi_before, user_before) = get_gui_resource_counts();
        for _ in 0..200 {
            run_one_cycle();
        }
        let (gdi_after, user_after) = get_gui_resource_counts();

        unsafe {
            let _ = DestroyWindow(test_hwnd);
        }

        assert!(
            gdi_after <= gdi_before,
            "GDI handle count grew across 200 cycles: before={gdi_before}, after={gdi_after}"
        );
        assert!(
            user_after <= user_before,
            "USER handle count grew across 200 cycles: before={user_before}, after={user_after}"
        );
    }

    #[test]
    fn dir_change_watcher_detects_write_and_is_idle_without_changes() {
        let dir = std::env::temp_dir().join(format!(
            "rune-mac-shell-dirwatch-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp watch dir");

        let mut watcher = DirChangeWatcher::new(&dir).expect("DirChangeWatcher::new");
        assert!(
            !watcher.take_changed(),
            "fresh watcher must report idle before any file write"
        );

        let target = dir.join("probe.json");
        std::fs::write(&target, br#"{"ok":true}"#).expect("write watched file");
        assert!(
            watcher.take_changed(),
            "watcher must detect newly written file"
        );
        assert!(
            !watcher.take_changed(),
            "watcher must return to idle immediately after draining change"
        );

        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enumerate_wts_processes_contains_self_and_frees_memory_cleanly() {
        let self_pid = unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
        let entries = enumerate_wts_processes().expect("WTSEnumerateProcessesW should succeed");
        assert!(
            entries.iter().any(|e| e.pid == self_pid && !e.exe_name_lower.is_empty()),
            "WTSEnumerateProcessesW snapshot must include current process pid={self_pid}"
        );
    }

    #[test]
    fn selected_gdi_object_and_memory_guards_preserve_handles_and_handle_null() {
        let _serial = PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use windows::Win32::Graphics::Gdi::CreateCompatibleBitmap;
        use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc};

        assert!(OwnedCoTaskMemPwstr::from_raw(PWSTR::null()).is_none());
        assert!(OwnedCoTaskMemPtr::<u32>::from_raw(std::ptr::null_mut()).is_none());
        assert!(OwnedPidl::from_raw(std::ptr::null_mut()).is_none());
        assert!(OwnedLocalPwstr::from_raw(PWSTR::null()).is_none());

        // `OwnedHGlobal` drops cleanly and `defuse()` transfers ownership without freeing.
        let h1 = unsafe { GlobalAlloc(GMEM_MOVEABLE, 32) }.expect("GlobalAlloc");
        drop(OwnedHGlobal::new(h1));
        let h2 = unsafe { GlobalAlloc(GMEM_MOVEABLE, 32) }.expect("GlobalAlloc");
        let mut g2 = OwnedHGlobal::new(h2);
        let raw_h2 = g2.defuse().expect("defuse should return handle");
        assert!(!raw_h2.0.is_null());
        drop(OwnedHGlobal::new(raw_h2));

        // `SelectedGdiObject` restores previous HBITMAP on drop with zero GDI handle leaks.
        let (gdi_before, _) = get_gui_resource_counts();
        for _ in 0..64 {
            let screen = OwnedScreenDc::acquire().expect("screen dc");
            let mem = OwnedCompatDc::create_compatible(Some(screen.0)).expect("compat dc");
            let raw_bmp = unsafe { CreateCompatibleBitmap(screen.0, 16, 16) };
            assert!(!raw_bmp.0.is_null());
            let bmp = OwnedHBitmap(raw_bmp);
            let _sel = SelectedGdiObject::select(&mem, bmp.0.into());
        }
        let (gdi_after, _) = get_gui_resource_counts();
        assert!(
            gdi_after <= gdi_before,
            "SelectedGdiObject leaked GDI handles: before={gdi_before}, after={gdi_after}"
        );
    }
}
