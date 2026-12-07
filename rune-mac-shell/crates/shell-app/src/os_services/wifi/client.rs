//! Cached `WlanOpenHandle(2)` client session, RAII `WlanMemGuard`, and UTF-16 / adapter helpers.

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows::Win32::NetworkManagement::WiFi::{
    WLAN_INTERFACE_INFO_LIST, WlanCloseHandle, WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle,
};
use windows::core::GUID;

/// Generic RAII wrapper for memory buffers allocated by Native Wifi (`WlanFreeMemory`).
pub struct WlanMemGuard<T>(pub *mut T);

impl<T> WlanMemGuard<T> {
    #[inline]
    pub fn as_ptr(&self) -> *const T {
        self.0
    }
}

impl<T> Drop for WlanMemGuard<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WlanFreeMemory(self.0.cast::<c_void>());
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

/// RAII wrapper around a `WlanOpenHandle` client handle calling `WlanCloseHandle` on drop.
pub struct WlanClientHandle(HANDLE);

// SAFETY: Native Wifi client handles are process-global RPC handles safe across threads when
// synchronized via `Mutex`.
unsafe impl Send for WlanClientHandle {}

impl WlanClientHandle {
    /// Opens a Native Wifi v2.0 client session.
    pub fn open() -> Option<Self> {
        let mut negotiated_version = 0u32;
        let mut handle = HANDLE::default();
        let rc = unsafe { WlanOpenHandle(2, None, &mut negotiated_version, &mut handle) };
        if rc == ERROR_SUCCESS.0 && !handle.is_invalid() && !handle.0.is_null() {
            Some(Self(handle))
        } else {
            None
        }
    }

    #[inline]
    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for WlanClientHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = WlanCloseHandle(self.0, None);
            }
            self.0 = HANDLE::default();
        }
    }
}

#[derive(Default)]
struct CachedWlanClient {
    handle: Option<WlanClientHandle>,
    retry_after: Option<Instant>,
}

static WLAN_CLIENT_CACHE: OnceLock<Mutex<CachedWlanClient>> = OnceLock::new();

pub(super) fn with_cached_wlan_client<R>(mut f: impl FnMut(HANDLE) -> Result<R, u32>) -> Option<R> {
    let cache = WLAN_CLIENT_CACHE.get_or_init(|| Mutex::new(CachedWlanClient::default()));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();

    if guard.handle.is_none() {
        if guard.retry_after.is_some_and(|until| now < until) {
            return None;
        }
        match WlanClientHandle::open() {
            Some(h) => {
                guard.retry_after = None;
                guard.handle = Some(h);
            }
            None => {
                guard.retry_after = Some(now + Duration::from_secs(10));
                return None;
            }
        }
    }

    let first_handle = guard.handle.as_ref()?.raw();
    match f(first_handle) {
        Ok(val) => Some(val),
        Err(_) => {
            // Handle may be stale (e.g., `wlansvc` restarted); drop and reopen once cleanly.
            guard.handle = None;
            match WlanClientHandle::open() {
                Some(h) => {
                    let raw = h.raw();
                    guard.retry_after = None;
                    guard.handle = Some(h);
                    f(raw).ok()
                }
                None => {
                    guard.retry_after = Some(now + Duration::from_secs(10));
                    None
                }
            }
        }
    }
}

pub(super) fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(super) fn utf16_slice_to_string(slice: &[u16]) -> String {
    let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..len])
}

pub(super) fn pick_adapter_guid(handle: HANDLE, preferred_guid: Option<u128>) -> Option<GUID> {
    let mut list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    let rc = unsafe { WlanEnumInterfaces(handle, None, &mut list_ptr) };
    if rc != ERROR_SUCCESS.0 || list_ptr.is_null() {
        if !list_ptr.is_null() {
            let _g = WlanMemGuard(list_ptr);
        }
        return None;
    }
    let _list_guard = WlanMemGuard(list_ptr);
    let count = unsafe { (*list_ptr).dwNumberOfItems as usize };
    if count == 0 {
        return None;
    }
    let ifaces = unsafe { std::slice::from_raw_parts((*list_ptr).InterfaceInfo.as_ptr(), count) };
    if let Some(pref) = preferred_guid
        && let Some(found) = ifaces.iter().find(|i| i.InterfaceGuid.to_u128() == pref)
    {
        return Some(found.InterfaceGuid);
    }
    Some(ifaces[0].InterfaceGuid)
}
