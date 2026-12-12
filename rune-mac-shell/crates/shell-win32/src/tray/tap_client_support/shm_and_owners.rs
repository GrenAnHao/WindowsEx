use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicU32, Ordering, fence};

use windows::Win32::Foundation::{FreeLibrary, HMODULE, HWND, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE,
    UnmapViewOfFile,
};
use windows::Win32::System::Threading::{PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowThreadProcessId, HHOOK, IsWindow, UnhookWindowsHookEx,
};
use windows::core::HSTRING;

use crate::raii::OwnedHandle;

// ---------------------------------------------------------------------------
// RAII Win32 helpers local to tap_client
// ---------------------------------------------------------------------------

pub(super) struct OwnedHModule(pub(super) HMODULE);

impl Drop for OwnedHModule {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = FreeLibrary(self.0);
            }
            self.0 = HMODULE::default();
        }
    }
}

pub(super) struct OwnedHook(pub(super) HHOOK);

impl Drop for OwnedHook {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = UnhookWindowsHookEx(self.0);
            }
            self.0 = HHOOK::default();
        }
    }
}

struct OwnedMapView(MEMORY_MAPPED_VIEW_ADDRESS);

impl Drop for OwnedMapView {
    fn drop(&mut self) {
        if !self.0.Value.is_null() {
            unsafe {
                let _ = UnmapViewOfFile(self.0);
            }
            self.0 = MEMORY_MAPPED_VIEW_ADDRESS::default();
        }
    }
}

pub(super) struct OwnedSharedStruct {
    _mapping: OwnedHandle,
    view: OwnedMapView,
}

impl OwnedSharedStruct {
    pub(super) fn create_and_write<T: Copy>(name: &str, value: &T) -> Option<Self> {
        let size = size_of::<T>() as u32;
        let wide = HSTRING::from(name);
        let raw_map = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size,
                &wide,
            )
        }
        .ok()?;
        let mapping = OwnedHandle::from_raw(raw_map)?;
        let view_addr = unsafe { MapViewOfFile(mapping.0, FILE_MAP_WRITE, 0, 0, size as usize) };
        if view_addr.Value.is_null() {
            return None;
        }
        let view = OwnedMapView(view_addr);
        let out = Self {
            _mapping: mapping,
            view,
        };
        out.write_initial(value);
        Some(out)
    }

    fn write_initial<T: Copy>(&self, value: &T) {
        assert!(size_of::<T>() >= 16);
        let dst = self.view.0.Value as *mut u8;
        let src = (value as *const T).cast::<u8>();
        unsafe {
            let magic_atomic = AtomicU32::from_ptr(dst.cast::<u32>());
            let seq_atomic = AtomicU32::from_ptr(dst.add(12).cast::<u32>());
            magic_atomic.store(0, Ordering::Relaxed);
            seq_atomic.store(1, Ordering::Relaxed);
            fence(Ordering::Release);
            for i in 4..size_of::<T>() {
                if !(12..16).contains(&i) {
                    std::ptr::write_volatile(dst.add(i), *src.add(i));
                }
            }
            let magic_val = std::ptr::read_unaligned(src.cast::<u32>());
            fence(Ordering::Release);
            magic_atomic.store(magic_val, Ordering::Release);
            seq_atomic.store(0, Ordering::Release);
        }
    }

    pub(super) fn write<T: Copy>(&self, value: &T) {
        assert!(size_of::<T>() >= 16);
        let dst = self.view.0.Value as *mut u8;
        let src = (value as *const T).cast::<u8>();
        unsafe {
            let magic_atomic = AtomicU32::from_ptr(dst.cast::<u32>());
            let seq_atomic = AtomicU32::from_ptr(dst.add(12).cast::<u32>());
            let prev = seq_atomic.load(Ordering::Relaxed);
            let odd = prev.wrapping_add(1) | 1;
            let even = odd.wrapping_add(1);
            magic_atomic.store(0, Ordering::Relaxed);
            seq_atomic.store(odd, Ordering::Relaxed);
            fence(Ordering::Release);
            for i in 4..size_of::<T>() {
                if !(12..16).contains(&i) {
                    std::ptr::write_volatile(dst.add(i), *src.add(i));
                }
            }
            let magic_val = std::ptr::read_unaligned(src.cast::<u32>());
            fence(Ordering::Release);
            magic_atomic.store(magic_val, Ordering::Release);
            seq_atomic.store(even, Ordering::Release);
        }
    }
}

// ---------------------------------------------------------------------------
// Active owner process watcher (zero periodic polling)
// ---------------------------------------------------------------------------

pub(super) struct OwnerProcessTracker {
    /// Active owner `HWND` -> `(owner_pid, active uid set)`.
    hwnd_to_pid: HashMap<isize, (u32, HashSet<u32>)>,
    /// Active `pid` -> `(refcount of HWNDs, OwnedHandle(PROCESS_SYNCHRONIZE))`.
    pid_handles: HashMap<u32, (usize, OwnedHandle)>,
}

impl OwnerProcessTracker {
    pub(super) fn new() -> Self {
        Self {
            hwnd_to_pid: HashMap::new(),
            pid_handles: HashMap::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.hwnd_to_pid.clear();
        self.pid_handles.clear();
    }

    pub(super) fn track_icon(&mut self, owner_hwnd: isize, uid: u32) {
        if owner_hwnd == 0 {
            return;
        }
        let hwnd = HWND(owner_hwnd as *mut c_void);
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if let Some(&(old_pid, _)) = self.hwnd_to_pid.get(&owner_hwnd) {
            if pid == 0 || pid == old_pid {
                if let Some((_, uids)) = self.hwnd_to_pid.get_mut(&owner_hwnd) {
                    uids.insert(uid);
                }
                return;
            }
            // `owner_hwnd` was recycled by Windows USER for a different process; drop stale PID association first.
            self.untrack_hwnd_all(owner_hwnd);
        }
        if pid == 0 {
            return;
        }
        let mut uids = HashSet::new();
        uids.insert(uid);
        self.hwnd_to_pid.insert(owner_hwnd, (pid, uids));
        if let Some((count, _)) = self.pid_handles.get_mut(&pid) {
            *count += 1;
            return;
        }
        if let Ok(handle) = OwnedHandle::open_process(PROCESS_SYNCHRONIZE, false, pid) {
            self.pid_handles.insert(pid, (1, handle));
        }
    }

    pub(super) fn untrack_icon(&mut self, owner_hwnd: isize, uid: u32) {
        let should_remove_hwnd = if let Some((_, uids)) = self.hwnd_to_pid.get_mut(&owner_hwnd) {
            uids.remove(&uid);
            uids.is_empty()
        } else {
            false
        };
        if should_remove_hwnd {
            self.untrack_hwnd_all(owner_hwnd);
        }
    }

    fn untrack_hwnd_all(&mut self, owner_hwnd: isize) {
        if let Some((pid, _)) = self.hwnd_to_pid.remove(&owner_hwnd) {
            let remove_pid = if let Some((count, _)) = self.pid_handles.get_mut(&pid) {
                *count = count.saturating_sub(1);
                *count == 0
            } else {
                false
            };
            if remove_pid {
                self.pid_handles.remove(&pid);
            }
        }
    }

    /// Appends up to `max_extra` tracked process handles to `handles` for `WaitForMultipleObjects`.
    pub(super) fn fill_wait_handles(&self, out: &mut Vec<windows::Win32::Foundation::HANDLE>, max_extra: usize) {
        for (_, (_, handle)) in self.pid_handles.iter().take(max_extra) {
            out.push(handle.0);
        }
    }

    /// Reaps any tracked owner whose process exited or whose `HWND` is no longer valid.
    pub(super) fn reap_dead_owners(&mut self) -> Vec<(isize, u32)> {
        let mut dead_pids = Vec::new();
        for (&pid, (_, handle)) in &self.pid_handles {
            let signaled = unsafe { WaitForSingleObject(handle.0, 0) } == WAIT_OBJECT_0;
            if signaled {
                dead_pids.push(pid);
            }
        }

        let mut dead_hwnds = Vec::new();
        for (&hwnd_raw, &(pid, _)) in &self.hwnd_to_pid {
            let hwnd_alive = unsafe { IsWindow(Some(HWND(hwnd_raw as *mut c_void))) }.as_bool();
            if !hwnd_alive || dead_pids.contains(&pid) {
                dead_hwnds.push((hwnd_raw, pid));
            }
        }

        for &(hwnd_raw, _) in &dead_hwnds {
            self.untrack_hwnd_all(hwnd_raw);
        }
        dead_hwnds
    }
}
