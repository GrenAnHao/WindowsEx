//! Shared-memory `RTPR` anchor rect table publisher (`Local\RuneMacShellTrayTapRects_<pid>`).
//!
//! While Explorer's native taskbar is hidden, `tray_tap.dll` reads this seqlock-protected
//! 32-slot MRU table to answer `WM_COPYDATA (dwData == 3)` (`Shell_NotifyIconGetRect`) queries
//! with the MenuBar's physical screen coordinates before delegating to `DefSubclassProc`.

use std::mem::{offset_of, size_of};
use std::ptr::{addr_of_mut, write_volatile};
use std::sync::atomic::{AtomicU32, Ordering, fence};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE,
    UnmapViewOfFile,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::core::HSTRING;

use crate::raii::OwnedHandle;
use crate::window_tracker::ScreenRectPx;

use super::tap_protocol::{
    TRAY_TAP_MAX_RECTS, TRAY_TAP_RECTS_MAGIC, TRAY_TAP_SHM_VERSION, tray_tap_rects_shm_name,
};
use super::types::parse_guid_str;

/// Single cached tray anchor rect entry inside [`TrayTapRectTable`] (48 bytes, 8-byte aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayTapRectEntry {
    pub hwnd: i64,
    pub uid: u32,
    pub has_guid: u32,
    pub guid: [u8; 16],
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl TrayTapRectEntry {
    /// Returns a zeroed empty entry.
    pub const fn empty() -> Self {
        Self {
            hwnd: 0,
            uid: 0,
            has_guid: 0,
            guid: [0u8; 16],
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        }
    }
}

/// Seqlock-protected MRU anchor rect table published to `tray_tap.dll` (1552 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayTapRectTable {
    pub magic: u32,
    pub version: u32,
    pub seq: u32,
    pub count: u32,
    pub entries: [TrayTapRectEntry; TRAY_TAP_MAX_RECTS],
}

impl TrayTapRectTable {
    /// Returns an empty `RTPR` table header with zeroed entries.
    pub const fn empty() -> Self {
        Self {
            magic: TRAY_TAP_RECTS_MAGIC,
            version: TRAY_TAP_SHM_VERSION,
            seq: 0,
            count: 0,
            entries: [TrayTapRectEntry::empty(); TRAY_TAP_MAX_RECTS],
        }
    }
}

const _: () = assert!(size_of::<TrayTapRectEntry>() == 48);
const _: () = assert!(offset_of!(TrayTapRectEntry, hwnd) == 0);
const _: () = assert!(offset_of!(TrayTapRectEntry, uid) == 8);
const _: () = assert!(offset_of!(TrayTapRectEntry, has_guid) == 12);
const _: () = assert!(offset_of!(TrayTapRectEntry, guid) == 16);
const _: () = assert!(offset_of!(TrayTapRectEntry, left) == 32);
const _: () = assert!(offset_of!(TrayTapRectEntry, top) == 36);
const _: () = assert!(offset_of!(TrayTapRectEntry, right) == 40);
const _: () = assert!(offset_of!(TrayTapRectEntry, bottom) == 44);

const _: () = assert!(size_of::<TrayTapRectTable>() == 16 + 32 * 48);
const _: () = assert!(offset_of!(TrayTapRectTable, magic) == 0);
const _: () = assert!(offset_of!(TrayTapRectTable, version) == 4);
const _: () = assert!(offset_of!(TrayTapRectTable, seq) == 8);
const _: () = assert!(offset_of!(TrayTapRectTable, count) == 12);
const _: () = assert!(offset_of!(TrayTapRectTable, entries) == 16);

struct OwnedMapView(MEMORY_MAPPED_VIEW_ADDRESS);

// SAFETY: Access to the mapped pointer is strictly serialized inside `RECT_PUBLISHER`.
unsafe impl Send for OwnedMapView {}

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

struct OwnedRectShm {
    _mapping: OwnedHandle,
    view: OwnedMapView,
}

// SAFETY: `OwnedRectShm` is held solely behind `RECT_PUBLISHER`'s `Mutex`.
unsafe impl Send for OwnedRectShm {}

impl OwnedRectShm {
    fn create(name: &str) -> Option<Self> {
        let size = size_of::<TrayTapRectTable>() as u32;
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
        Some(Self {
            _mapping: mapping,
            view: OwnedMapView(view_addr),
        })
    }

    fn as_table_mut_ptr(&self) -> *mut TrayTapRectTable {
        self.view.0.Value as *mut TrayTapRectTable
    }
}

struct TapRectPublisher {
    entries: Vec<TrayTapRectEntry>,
    seq: u32,
    shm: Option<OwnedRectShm>,
}

impl TapRectPublisher {
    fn new() -> Self {
        Self {
            entries: Vec::with_capacity(TRAY_TAP_MAX_RECTS),
            seq: 0,
            shm: None,
        }
    }
}

static RECT_PUBLISHER: OnceLock<Mutex<TapRectPublisher>> = OnceLock::new();

pub(in crate::tray) fn parse_guid_windows_bytes(raw: &str) -> Option<[u8; 16]> {
    let g = parse_guid_str(raw)?;
    let mut bytes = [0u8; 16];
    bytes[0..4].copy_from_slice(&g.data1.to_le_bytes());
    bytes[4..6].copy_from_slice(&g.data2.to_le_bytes());
    bytes[6..8].copy_from_slice(&g.data3.to_le_bytes());
    bytes[8..16].copy_from_slice(&g.data4);
    bytes.iter().any(|&b| b != 0).then_some(bytes)
}

/// Inserts or promotes `entry` to the front of the 32-slot MRU cache.
pub(in crate::tray) fn upsert_rect_entry(
    entries: &mut Vec<TrayTapRectEntry>,
    entry: TrayTapRectEntry,
) {
    if entry.has_guid != 0 {
        entries.retain(|e| {
            let same_guid = e.has_guid != 0 && e.guid == entry.guid;
            let same_untyped_hwnd_uid =
                entry.hwnd != 0 && e.has_guid == 0 && e.hwnd == entry.hwnd && e.uid == entry.uid;
            !same_guid && !same_untyped_hwnd_uid
        });
    } else if entry.hwnd != 0 {
        entries.retain(|e| !(e.has_guid == 0 && e.hwnd == entry.hwnd && e.uid == entry.uid));
    }
    if entries.len() >= TRAY_TAP_MAX_RECTS {
        entries.truncate(TRAY_TAP_MAX_RECTS - 1);
    }
    entries.insert(0, entry);
}

/// Writes `entries` into shared memory `ptr` guarded by an odd/even seqlock counter.
///
/// # Safety
/// `ptr` must be valid, properly aligned, and exclusively owned by the writer thread.
pub(in crate::tray) unsafe fn write_rect_table_seqlock(
    ptr: *mut TrayTapRectTable,
    seq: &mut u32,
    entries: &[TrayTapRectEntry],
) {
    let count = entries.len().min(TRAY_TAP_MAX_RECTS);
    let odd = seq.wrapping_add(1) | 1;
    let even = odd.wrapping_add(1);
    *seq = even;

    let mut fixed = [TrayTapRectEntry::empty(); TRAY_TAP_MAX_RECTS];
    fixed[..count].copy_from_slice(&entries[..count]);

    unsafe {
        let magic_atomic = AtomicU32::from_ptr(addr_of_mut!((*ptr).magic));
        let seq_atomic = AtomicU32::from_ptr(addr_of_mut!((*ptr).seq));
        seq_atomic.store(odd, Ordering::Relaxed);
        fence(Ordering::Release);
        magic_atomic.store(TRAY_TAP_RECTS_MAGIC, Ordering::Relaxed);
        write_volatile(addr_of_mut!((*ptr).version), TRAY_TAP_SHM_VERSION);
        write_volatile(addr_of_mut!((*ptr).count), count as u32);
        write_volatile(addr_of_mut!((*ptr).entries), fixed);
        fence(Ordering::Release);
        seq_atomic.store(even, Ordering::Release);
    }
}

/// Publishes the MenuBar's physical icon rect for `Shell_NotifyIconGetRect` (`dwData == 3`).
pub(in crate::tray) fn publish_tray_anchor_rect(
    hwnd: isize,
    uid: u32,
    guid: Option<&str>,
    rect: ScreenRectPx,
) {
    if rect.is_empty() {
        return;
    }
    let guid_bytes = guid.and_then(parse_guid_windows_bytes);
    if hwnd == 0 && guid_bytes.is_none() {
        return;
    }

    let entry = TrayTapRectEntry {
        hwnd: hwnd as i64,
        uid,
        has_guid: u32::from(guid_bytes.is_some()),
        guid: guid_bytes.unwrap_or([0u8; 16]),
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };

    let publisher_lock = RECT_PUBLISHER.get_or_init(|| Mutex::new(TapRectPublisher::new()));
    let Ok(mut state) = publisher_lock.lock() else {
        return;
    };
    upsert_rect_entry(&mut state.entries, entry);

    if state.shm.is_none() {
        let pid = unsafe { GetCurrentProcessId() };
        state.shm = OwnedRectShm::create(&tray_tap_rects_shm_name(pid));
    }
    let Some(shm) = state.shm.as_ref() else {
        return;
    };
    let table_ptr = shm.as_table_mut_ptr();
    if table_ptr.is_null() {
        return;
    }
    let mut seq = state.seq;
    let snapshot = state.entries.clone();
    // SAFETY: `table_ptr` points to the process-owned `RTPR` mapping serialized by `RECT_PUBLISHER`.
    unsafe {
        write_rect_table_seqlock(table_ptr, &mut seq, &snapshot);
    }
    state.seq = seq;
}

/// Temporarily clears `RTPR` SHM entries while running `f` (e.g. a direct Explorer
/// `Shell_NotifyIconGetRect` probe), restoring the cached entries on drop including on panic.
pub(in crate::tray) fn with_tap_rect_answers_suspended<T>(f: impl FnOnce() -> T) -> T {
    let Some(publisher_lock) = OnceLock::get(&RECT_PUBLISHER) else {
        return f();
    };
    let Ok(mut state) = publisher_lock.lock() else {
        return f();
    };
    struct RestoreGuard<'a> {
        state: std::sync::MutexGuard<'a, TapRectPublisher>,
        cleared: bool,
    }
    impl Drop for RestoreGuard<'_> {
        fn drop(&mut self) {
            if !self.cleared {
                return;
            }
            let mut seq = self.state.seq;
            let snapshot = self.state.entries.clone();
            if let Some(table_ptr) = self
                .state
                .shm
                .as_ref()
                .map(OwnedRectShm::as_table_mut_ptr)
                .filter(|p| !p.is_null())
            {
                // SAFETY: `table_ptr` points to the process-owned `RTPR` mapping serialized by `RECT_PUBLISHER`.
                unsafe {
                    write_rect_table_seqlock(table_ptr, &mut seq, &snapshot);
                }
                self.state.seq = seq;
            }
        }
    }

    let cleared = if !state.entries.is_empty()
        && let Some(table_ptr) = state
            .shm
            .as_ref()
            .map(OwnedRectShm::as_table_mut_ptr)
            .filter(|p| !p.is_null())
    {
        let mut seq = state.seq;
        // SAFETY: `table_ptr` points to the process-owned `RTPR` mapping serialized by `RECT_PUBLISHER`.
        unsafe {
            write_rect_table_seqlock(table_ptr, &mut seq, &[]);
        }
        state.seq = seq;
        true
    } else {
        false
    };
    let _guard = RestoreGuard { state, cleared };
    f()
}
