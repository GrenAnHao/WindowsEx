//! Shared-memory `RTPR` reader and `WM_COPYDATA (dwData == 3)` (`Shell_NotifyIconGetRect`)
//! responder for `tray_tap.dll`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows::Win32::Foundation::{LPARAM, LRESULT};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;

use crate::protocol::{
    MAX_RECT_ENTRIES, RECTS_MAGIC, SHELL_TRAY_MAGIC, SHM_VERSION, TRAY_TAP_RECTS_SIZE,
    format_rects_shm_name_wide_nul,
};
use crate::raii::{OwnedHandle, OwnedMapView, open_file_mapping_read};

/// Single cached tray anchor rect entry inside [`TrayTapRectTable`] (48 bytes, 8-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    /// Returns a zeroed empty rect table slot.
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

/// Seqlock-protected MRU anchor rect table published by the host process (`1552` bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayTapRectTable {
    pub magic: u32,
    pub version: u32,
    pub seq: u32,
    pub count: u32,
    pub entries: [TrayTapRectEntry; MAX_RECT_ENTRIES],
}

const _: () = assert!(std::mem::size_of::<TrayTapRectEntry>() == 48);
const _: () = assert!(std::mem::offset_of!(TrayTapRectEntry, hwnd) == 0);
const _: () = assert!(std::mem::offset_of!(TrayTapRectEntry, uid) == 8);
const _: () = assert!(std::mem::offset_of!(TrayTapRectEntry, has_guid) == 12);
const _: () = assert!(std::mem::offset_of!(TrayTapRectEntry, guid) == 16);
const _: () = assert!(std::mem::offset_of!(TrayTapRectEntry, left) == 32);
const _: () = assert!(std::mem::size_of::<TrayTapRectTable>() == TRAY_TAP_RECTS_SIZE);
const _: () = assert!(std::mem::offset_of!(TrayTapRectTable, entries) == 16);

/// Parsed `Shell_NotifyIconGetRect` query payload from `WM_COPYDATA (dwData == 3)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedNotifyIconRectQuery {
    pub message: u32,
    pub cb_size: u32,
    pub hwnd_u32: u32,
    pub uid: u32,
    pub guid: Option<[u8; 16]>,
}

#[inline]
fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let slice: [u8; 4] = buf.get(off..off.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(slice))
}

#[inline]
fn read_i64_le(buf: &[u8], off: usize) -> Option<i64> {
    let slice: [u8; 8] = buf.get(off..off.checked_add(8)?)?.try_into().ok()?;
    Some(i64::from_le_bytes(slice))
}

fn read_nonzero_guid_bytes(buf: &[u8], off: usize) -> Option<[u8; 16]> {
    let slice = buf.get(off..off + 16)?;
    let mut guid = [0u8; 16];
    guid.copy_from_slice(slice);
    guid.iter().any(|&b| b != 0).then_some(guid)
}

/// Parses Win11 `WM_COPYDATA (dwData == 3)` (`Shell_NotifyIconGetRect`) wire payload.
pub fn parse_notify_icon_rect_query(buf: &[u8]) -> Option<ParsedNotifyIconRectQuery> {
    if buf.len() < 36 || read_u32_le(buf, 0)? != SHELL_TRAY_MAGIC {
        return None;
    }
    let message = read_u32_le(buf, 4)?;
    let cb_size = read_u32_le(buf, 8)?;
    if buf.len() >= 40 && cb_size >= 32 {
        Some(ParsedNotifyIconRectQuery {
            message,
            cb_size,
            hwnd_u32: read_u32_le(buf, 16)?,
            uid: read_u32_le(buf, 20)?,
            guid: read_nonzero_guid_bytes(buf, 24),
        })
    } else {
        Some(ParsedNotifyIconRectQuery {
            message,
            cb_size,
            hwnd_u32: read_u32_le(buf, 12)?,
            uid: read_u32_le(buf, 16)?,
            guid: read_nonzero_guid_bytes(buf, 20),
        })
    }
}

/// Decodes a byte snapshot of [`TrayTapRectTable`] if magic, version, and even seqlock match.
pub fn decode_rect_table_from_bytes(bytes: &[u8]) -> Option<TrayTapRectTable> {
    if bytes.len() < TRAY_TAP_RECTS_SIZE {
        return None;
    }
    let magic = read_u32_le(bytes, 0)?;
    let version = read_u32_le(bytes, 4)?;
    let seq = read_u32_le(bytes, 8)?;
    let count = read_u32_le(bytes, 12)?;
    if magic != RECTS_MAGIC || version != SHM_VERSION || (seq & 1) != 0 {
        return None;
    }
    let bounded = (count as usize).min(MAX_RECT_ENTRIES);
    let mut entries = [TrayTapRectEntry::empty(); MAX_RECT_ENTRIES];
    for (idx, dst) in entries[..bounded].iter_mut().enumerate() {
        let base = 16 + idx * 48;
        let mut guid = [0u8; 16];
        guid.copy_from_slice(&bytes[base + 16..base + 32]);
        *dst = TrayTapRectEntry {
            hwnd: read_i64_le(bytes, base)?,
            uid: read_u32_le(bytes, base + 8)?,
            has_guid: read_u32_le(bytes, base + 12)?,
            guid,
            left: read_u32_le(bytes, base + 32)? as i32,
            top: read_u32_le(bytes, base + 36)? as i32,
            right: read_u32_le(bytes, base + 40)? as i32,
            bottom: read_u32_le(bytes, base + 44)? as i32,
        };
    }
    Some(TrayTapRectTable {
        magic,
        version,
        seq,
        count: bounded as u32,
        entries,
    })
}

#[inline]
fn hwnd_u32_matches_entry(entry_hwnd: i64, query_hwnd_u32: u32) -> bool {
    query_hwnd_u32 != 0
        && (entry_hwnd == i64::from(query_hwnd_u32)
            || entry_hwnd == i64::from(query_hwnd_u32 as i32))
}

/// Finds the best matching non-empty rect entry in `table` for `query`.
pub fn find_tap_rect_entry(
    table: &TrayTapRectTable,
    query: &ParsedNotifyIconRectQuery,
) -> Option<TrayTapRectEntry> {
    if table.magic != RECTS_MAGIC || table.version != SHM_VERSION {
        return None;
    }
    let count = (table.count as usize).min(MAX_RECT_ENTRIES);
    let live = &table.entries[..count];
    if let Some(q_guid) = query.guid
        && let Some(hit) = live
            .iter()
            .find(|e| e.right > e.left && e.bottom > e.top && e.has_guid != 0 && e.guid == q_guid)
    {
        return Some(*hit);
    }
    if query.hwnd_u32 != 0
        && let Some(hit) = live.iter().find(|e| {
            e.right > e.left
                && e.bottom > e.top
                && hwnd_u32_matches_entry(e.hwnd, query.hwnd_u32)
                && e.uid == query.uid
        })
    {
        return Some(*hit);
    }
    if query.guid.is_none() && query.hwnd_u32 != 0 {
        return live
            .iter()
            .find(|e| {
                e.right > e.left
                    && e.bottom > e.top
                    && hwnd_u32_matches_entry(e.hwnd, query.hwnd_u32)
            })
            .copied();
    }
    None
}

/// Packs `(top, left)` (`message == 1`) or `(height, width)` (`message == 2`) for `dwData == 3`.
pub fn pack_get_rect_lresult(message: u32, entry: &TrayTapRectEntry) -> Option<isize> {
    if entry.right <= entry.left || entry.bottom <= entry.top {
        return None;
    }
    let packed: u32 = match message {
        1 => ((entry.top as i16 as u16 as u32) << 16) | (entry.left as i16 as u16 as u32),
        2 => {
            let w = (entry.right - entry.left).max(0);
            let h = (entry.bottom - entry.top).max(0);
            ((h as i16 as u16 as u32) << 16) | (w as i16 as u16 as u32)
        }
        _ => return None,
    };
    Some(packed as usize as isize)
}

struct CachedRectMapping {
    host_pid: u32,
    _mapping: OwnedHandle,
    view: OwnedMapView,
}

// SAFETY: `OwnedMapView` maps process-wide read-only pages (`FILE_MAP_READ`) accessed solely while
// holding `CACHED_RECT_SHM`'s `Mutex`.
unsafe impl Send for CachedRectMapping {}

static CACHED_RECT_SHM: Mutex<Option<CachedRectMapping>> = Mutex::new(None);

/// Unmaps and drops any cached read-only `RTPR` mapping before DLL unload.
pub fn clear_cached_rect_mapping() {
    let mut guard = match CACHED_RECT_SHM.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    *guard = None;
}

fn read_host_rect_table(host_pid: u32, shutting_down: &AtomicBool) -> Option<TrayTapRectTable> {
    if shutting_down.load(Ordering::Acquire) {
        return None;
    }
    let Ok(mut cache) = CACHED_RECT_SHM.try_lock() else {
        return None;
    };
    if shutting_down.load(Ordering::Acquire) {
        *cache = None;
        return None;
    }
    if cache.as_ref().is_none_or(|c| c.host_pid != host_pid) {
        *cache = None;
        let name = format_rects_shm_name_wide_nul(host_pid);
        let mapping = open_file_mapping_read(&name)?;
        let view = OwnedMapView::map_read(&mapping, TRAY_TAP_RECTS_SIZE)?;
        *cache = Some(CachedRectMapping {
            host_pid,
            _mapping: mapping,
            view,
        });
    }
    let cached = cache.as_ref()?;
    let mut snapshot = [0u8; TRAY_TAP_RECTS_SIZE];
    if !cached
        .view
        .read_seqlock_snapshot(RECTS_MAGIC, 8, &mut snapshot)
    {
        return None;
    }
    decode_rect_table_from_bytes(&snapshot)
}

/// Attempts to answer `WM_COPYDATA (dwData == 3)` directly from the host's `RTPR` SHM table.
pub fn try_answer_copydata_get_rect(
    lparam: LPARAM,
    host_pid_slot: &AtomicU32,
    shutting_down: &AtomicBool,
    max_copydata_len: usize,
) -> Option<LRESULT> {
    if shutting_down.load(Ordering::Acquire) {
        return None;
    }
    let host_pid = host_pid_slot.load(Ordering::Acquire);
    if host_pid == 0 {
        return None;
    }
    let cds_ptr = lparam.0 as *const COPYDATASTRUCT;
    if cds_ptr.is_null() {
        return None;
    }
    // SAFETY: Win32 guarantees `lparam` points to a valid `COPYDATASTRUCT` during `WM_COPYDATA`.
    let cds = unsafe { &*cds_ptr };
    if cds.dwData != 3 || cds.lpData.is_null() {
        return None;
    }
    let cb = cds.cbData as usize;
    if !(36..=max_copydata_len).contains(&cb) {
        return None;
    }
    let len = cb.min(64);
    // SAFETY: `cds.lpData` is valid for `cds.cbData` bytes for the duration of `WM_COPYDATA`.
    let slice = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, len) };
    let query = parse_notify_icon_rect_query(slice)?;
    if query.message != 1 && query.message != 2 {
        return None;
    }
    let table = read_host_rect_table(host_pid, shutting_down)?;
    let entry = find_tap_rect_entry(&table, &query)?;
    let packed = pack_get_rect_lresult(query.message, &entry)?;
    Some(LRESULT(packed))
}
