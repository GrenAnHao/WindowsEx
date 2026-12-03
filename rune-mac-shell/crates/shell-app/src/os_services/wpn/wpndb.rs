//! Single-source read-only `wpndatabase.db` reader (`winsqlite3.dll`, Design D3).
//!
//! All `sqlite3_open_v2` usage across the workspace is strictly confined to this module (enforced
//! by `architecture_lints.rs`).
//!
//! # Query Strategy
//! 1. **Fast path (zero `%TEMP%` copy)**: Opens `%LOCALAPPDATA%\Microsoft\Windows\Notifications\wpndatabase.db`
//!    directly with `SQLITE_OPEN_READONLY` + `sqlite3_busy_timeout(80)`, queries `Id > last_id`,
//!    and immediately closes the connection so WAL checkpoints are never stalled.
//! 2. **WAL visibility retry**: [`toasts_since_with_retry`] retries up to `3 × 15 ms` when an
//!    event arrives just before a WAL commit becomes visible.
//! 3. **Snapshot fallback**: When direct open fails or SQLite returns `SQLITE_BUSY` / error during
//!    step/prepare, copies `wpndatabase.db` + `-wal` into a unique RAII `%TEMP%` snapshot (deleted
//!    unconditionally on drop) and replays the read cleanly.
//! 4. **Legacy compatibility**: [`install_badges_db_hooks`] registers [`query_action_center_toasts`]
//!    and [`query_action_center_toast_details`] into `shell_win32::badges` so existing callers
//!    route through this single SQLite reader.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Once, OnceLock};
use std::time::Duration;

use shell_win32::raii::OwnedLibrary;
use shell_win32::{
    ActionCenterToast, ActionCenterToastDetail, current_windows_filetime, filetime_to_unix_secs,
    friendly_app_name_from_primary_id, resolve_toast_icon_uri,
};

use super::toast_xml::parse_toast_xml;

const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const DIRECT_BUSY_TIMEOUT_MS: c_int = 80;
const SNAPSHOT_BUSY_TIMEOUT_MS: c_int = 150;
const WAL_RETRY_COUNT: usize = 3;
const WAL_RETRY_INTERVAL: Duration = Duration::from_millis(15);

static SNAPSHOT_SEQ: AtomicU64 = AtomicU64::new(1);
static BADGES_HOOKS_INIT: Once = Once::new();

/// Single toast record queried from `wpndatabase.db` (`Notification` + `NotificationHandler` +
/// optional `HandlerAssets` enrichment).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastRow {
    pub id: u32,
    pub handler_id: i64,
    pub aumid: String,
    pub parent_id: Option<String>,
    pub payload: String,
    pub tag: String,
    pub group: String,
    pub arrival_time: i64,
    pub display_name: Option<String>,
    pub handler_icon_uri: Option<String>,
    pub handler_launch_args: Option<String>,
}

/// Indicates whether a query succeeded on the zero-copy direct read-only path or fell back to a
/// `%TEMP%` snapshot copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryPathUsed {
    DirectReadOnly,
    TempSnapshotFallback,
}

type FnSqliteOpenV2 =
    unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type FnSqliteClose = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnSqliteBusyTimeout = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type FnSqlitePrepareV2 = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    c_int,
    *mut *mut c_void,
    *mut *const c_char,
) -> c_int;
type FnSqliteStep = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnSqliteFinalize = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnSqliteColumnText = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;
type FnSqliteColumnInt64 = unsafe extern "C" fn(*mut c_void, c_int) -> i64;
type FnSqliteColumnBlob = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_void;
type FnSqliteColumnBytes = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
#[cfg(test)]
type FnSqliteExec = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    *const c_void,
    *mut c_void,
    *mut *mut c_char,
) -> c_int;

struct WinSqliteApi {
    _lib: OwnedLibrary,
    open_v2: FnSqliteOpenV2,
    close: FnSqliteClose,
    busy_timeout: FnSqliteBusyTimeout,
    prepare_v2: FnSqlitePrepareV2,
    step: FnSqliteStep,
    finalize: FnSqliteFinalize,
    column_text: FnSqliteColumnText,
    column_int64: FnSqliteColumnInt64,
    column_blob: Option<FnSqliteColumnBlob>,
    column_bytes: Option<FnSqliteColumnBytes>,
    #[cfg(test)]
    exec: Option<FnSqliteExec>,
}

static WINSQLITE_API: OnceLock<Option<WinSqliteApi>> = OnceLock::new();

fn winsqlite_api() -> Option<&'static WinSqliteApi> {
    WINSQLITE_API
        .get_or_init(|| {
            let lib = OwnedLibrary::load("winsqlite3.dll")?;
            unsafe {
                macro_rules! load_sym {
                    ($name:expr, $ty:ty) => {{
                        let ptr = lib.proc_address($name)?;
                        std::mem::transmute::<*const c_void, $ty>(ptr)
                    }};
                }
                let open_v2 = load_sym!(c"sqlite3_open_v2", FnSqliteOpenV2);
                let close = load_sym!(c"sqlite3_close", FnSqliteClose);
                let busy_timeout = load_sym!(c"sqlite3_busy_timeout", FnSqliteBusyTimeout);
                let prepare_v2 = load_sym!(c"sqlite3_prepare_v2", FnSqlitePrepareV2);
                let step = load_sym!(c"sqlite3_step", FnSqliteStep);
                let finalize = load_sym!(c"sqlite3_finalize", FnSqliteFinalize);
                let column_text = load_sym!(c"sqlite3_column_text", FnSqliteColumnText);
                let column_int64 = load_sym!(c"sqlite3_column_int64", FnSqliteColumnInt64);
                let column_blob = lib
                    .proc_address(c"sqlite3_column_blob")
                    .map(|p| std::mem::transmute::<*const c_void, FnSqliteColumnBlob>(p));
                let column_bytes = lib
                    .proc_address(c"sqlite3_column_bytes")
                    .map(|p| std::mem::transmute::<*const c_void, FnSqliteColumnBytes>(p));
                #[cfg(test)]
                let exec = lib
                    .proc_address(c"sqlite3_exec")
                    .map(|p| std::mem::transmute::<*const c_void, FnSqliteExec>(p));
                Some(WinSqliteApi {
                    _lib: lib,
                    open_v2,
                    close,
                    busy_timeout,
                    prepare_v2,
                    step,
                    finalize,
                    column_text,
                    column_int64,
                    column_blob,
                    column_bytes,
                    #[cfg(test)]
                    exec,
                })
            }
        })
        .as_ref()
}

/// RAII guard for a temporary `wpndatabase.db` snapshot copy (`db`, `-wal`, `-shm`) that deletes
/// all three files unconditionally on drop.
struct TempDbFiles {
    db_path: PathBuf,
    wal_path: PathBuf,
    shm_path: PathBuf,
}

impl Drop for TempDbFiles {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.db_path);
        let _ = std::fs::remove_file(&self.wal_path);
        let _ = std::fs::remove_file(&self.shm_path);
    }
}

/// Returns `%LOCALAPPDATA%\Microsoft\Windows\Notifications`.
pub fn default_notifications_dir() -> Option<PathBuf> {
    let local_app = std::env::var_os("LOCALAPPDATA")?;
    Some(
        PathBuf::from(local_app)
            .join("Microsoft")
            .join("Windows")
            .join("Notifications"),
    )
}

/// Returns `%LOCALAPPDATA%\Microsoft\Windows\Notifications\wpndatabase.db`.
pub fn default_wpndatabase_path() -> Option<PathBuf> {
    Some(default_notifications_dir()?.join("wpndatabase.db"))
}

fn create_temp_snapshot(src_db: &Path, snap_dir: &Path) -> Option<TempDbFiles> {
    if !src_db.is_file() {
        return None;
    }
    let _ = std::fs::create_dir_all(snap_dir);
    let seq = SNAPSHOT_SEQ.fetch_add(1, Ordering::Relaxed);
    let stem = format!("rune-wpn-snap-{}-{seq}.db", std::process::id());
    let snap = TempDbFiles {
        db_path: snap_dir.join(&stem),
        wal_path: snap_dir.join(format!("{stem}-wal")),
        shm_path: snap_dir.join(format!("{stem}-shm")),
    };

    if std::fs::copy(src_db, &snap.db_path).is_err() {
        return None;
    }
    let src_wal = PathBuf::from(format!("{}-wal", src_db.to_string_lossy()));
    if src_wal.is_file() {
        let _ = std::fs::copy(&src_wal, &snap.wal_path);
    }
    // Intentionally omit copying stale `-shm`: opening the snapshot copy READWRITE lets SQLite
    // rebuild the WAL index cleanly from all committed frames in `-wal`, and `TempDbFiles::drop`
    // removes all three files (`.db`, `-wal`, `-shm`) when finished.
    Some(snap)
}

#[derive(Debug, Clone, Copy)]
enum DirectOpenPolicy {
    Normal { busy_timeout_ms: c_int },
    #[cfg(test)]
    ForceDirectFailure,
}

fn with_db_ro_at_impl<T>(
    src_db: &Path,
    snap_dir: &Path,
    policy: DirectOpenPolicy,
    f: impl Fn(&WinSqliteApi, *mut c_void) -> Result<T, c_int>,
) -> Option<(T, QueryPathUsed)> {
    if !src_db.is_file() {
        return None;
    }
    let api = winsqlite_api()?;

    // 1. Fast path: SQLITE_OPEN_READONLY + short busy_timeout directly against live DB (0 copies).
    if let DirectOpenPolicy::Normal { busy_timeout_ms } = policy
        && let Ok(c_path) = CString::new(src_db.to_string_lossy().as_bytes())
    {
        unsafe {
            let mut db: *mut c_void = std::ptr::null_mut();
            let rc = (api.open_v2)(
                c_path.as_ptr(),
                &mut db,
                SQLITE_OPEN_READONLY,
                std::ptr::null(),
            );
            if rc == SQLITE_OK && !db.is_null() {
                (api.busy_timeout)(db, busy_timeout_ms);
                let out = f(api, db);
                (api.close)(db);
                if let Ok(val) = out {
                    return Some((val, QueryPathUsed::DirectReadOnly));
                }
            } else if !db.is_null() {
                (api.close)(db);
            }
        }
    }

    // 2. Fallback path: copy DB + WAL into unique RAII temp snapshot and open cleanly.
    let snap = create_temp_snapshot(src_db, snap_dir)?;
    let c_snap = CString::new(snap.db_path.to_string_lossy().as_bytes()).ok()?;
    unsafe {
        let mut db: *mut c_void = std::ptr::null_mut();
        let rc = (api.open_v2)(
            c_snap.as_ptr(),
            &mut db,
            SQLITE_OPEN_READWRITE,
            std::ptr::null(),
        );
        if rc != SQLITE_OK || db.is_null() {
            if !db.is_null() {
                (api.close)(db);
            }
            return None;
        }
        (api.busy_timeout)(db, SNAPSHOT_BUSY_TIMEOUT_MS);
        let out = f(api, db);
        (api.close)(db);
        out.ok().map(|v| (v, QueryPathUsed::TempSnapshotFallback))
    }
}

fn with_db_ro_at<T>(
    src_db: &Path,
    f: impl Fn(&WinSqliteApi, *mut c_void) -> Result<T, c_int>,
) -> Option<T> {
    let snap_dir = std::env::temp_dir();
    with_db_ro_at_impl(
        src_db,
        &snap_dir,
        DirectOpenPolicy::Normal {
            busy_timeout_ms: DIRECT_BUSY_TIMEOUT_MS,
        },
        f,
    )
    .map(|(v, _)| v)
}

unsafe fn read_utf8_col(api: &WinSqliteApi, stmt: *mut c_void, col: c_int) -> String {
    unsafe {
        if let (Some(col_blob), Some(col_bytes)) = (api.column_blob, api.column_bytes) {
            let len = col_bytes(stmt, col);
            let ptr = col_blob(stmt, col);
            if !ptr.is_null() && len > 0 {
                let slice = std::slice::from_raw_parts(ptr as *const u8, len as usize);
                return String::from_utf8_lossy(slice).replace('\0', "");
            }
        }
        let raw = (api.column_text)(stmt, col);
        if raw.is_null() {
            String::new()
        } else {
            CStr::from_ptr(raw)
                .to_string_lossy()
                .replace('\0', "")
        }
    }
}

#[derive(Default)]
struct HandlerAssetMeta {
    display_name: Option<String>,
    icon_uri: Option<String>,
    launch_args: Option<String>,
}

unsafe fn load_handler_assets(
    api: &WinSqliteApi,
    db: *mut c_void,
) -> HashMap<i64, HandlerAssetMeta> {
    let mut assets: HashMap<i64, HandlerAssetMeta> = HashMap::new();
    let sql = c"SELECT HandlerId, AssetKey, AssetValue FROM HandlerAssets";
    let mut stmt: *mut c_void = std::ptr::null_mut();
    unsafe {
        if (api.prepare_v2)(db, sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) != SQLITE_OK
            || stmt.is_null()
        {
            return assets;
        }
        loop {
            let rc = (api.step)(stmt);
            if rc != SQLITE_ROW {
                break;
            }
            let hid = (api.column_int64)(stmt, 0);
            let k = read_utf8_col(api, stmt, 1);
            let v = read_utf8_col(api, stmt, 2).trim().to_string();
            if v.is_empty() {
                continue;
            }
            let entry = assets.entry(hid).or_default();
            if k.eq_ignore_ascii_case("DisplayName") {
                entry.display_name = Some(v);
            } else if k.eq_ignore_ascii_case("IconUri") {
                entry.icon_uri = Some(v);
            } else if k.eq_ignore_ascii_case("LaunchArgs") {
                entry.launch_args = Some(v);
            }
        }
        (api.finalize)(stmt);
    }
    assets
}

unsafe fn query_toast_rows_sql(
    api: &WinSqliteApi,
    db: *mut c_void,
    sql_with_parent: &str,
    sql_minimal: &str,
) -> Result<Vec<ToastRow>, c_int> {
    unsafe {
        let mut stmt: *mut c_void = std::ptr::null_mut();
        let mut has_parent = false;
        let mut last_rc = SQLITE_OK;

        if let Ok(c_sql) = CString::new(sql_with_parent) {
            let rc = (api.prepare_v2)(db, c_sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut());
            if rc == SQLITE_OK && !stmt.is_null() {
                has_parent = true;
            } else {
                last_rc = rc;
                stmt = std::ptr::null_mut();
            }
        }
        if !has_parent {
            let c_sql = CString::new(sql_minimal).map_err(|_| -1)?;
            let rc = (api.prepare_v2)(db, c_sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut());
            if rc != SQLITE_OK || stmt.is_null() {
                return Err(if rc != SQLITE_OK { rc } else { last_rc });
            }
        }

        let mut rows = Vec::new();
        let final_rc = loop {
            let rc = (api.step)(stmt);
            if rc == SQLITE_ROW {
                let id_i64 = (api.column_int64)(stmt, 0);
                let id = u32::try_from(id_i64).unwrap_or(0);
                let handler_id = (api.column_int64)(stmt, 1);
                let aumid = read_utf8_col(api, stmt, 2).trim().to_string();
                let (parent_id, payload_idx) = if has_parent {
                    let p = read_utf8_col(api, stmt, 3).trim().to_string();
                    ((!p.is_empty()).then_some(p), 4)
                } else {
                    (None, 3)
                };
                let payload = read_utf8_col(api, stmt, payload_idx);
                let tag = read_utf8_col(api, stmt, payload_idx + 1).trim().to_string();
                let group = read_utf8_col(api, stmt, payload_idx + 2).trim().to_string();
                let arrival_time = (api.column_int64)(stmt, payload_idx + 3);
                rows.push(ToastRow {
                    id,
                    handler_id,
                    aumid,
                    parent_id,
                    payload,
                    tag,
                    group,
                    arrival_time,
                    display_name: None,
                    handler_icon_uri: None,
                    handler_launch_args: None,
                });
            } else {
                break rc;
            }
        };
        (api.finalize)(stmt);

        if final_rc != SQLITE_DONE {
            return Err(final_rc);
        }

        if !rows.is_empty() {
            let assets = load_handler_assets(api, db);
            for row in &mut rows {
                if let Some(asset) = assets.get(&row.handler_id) {
                    row.display_name = asset.display_name.clone();
                    row.handler_icon_uri = asset.icon_uri.clone();
                    row.handler_launch_args = asset.launch_args.clone();
                }
            }
        }

        Ok(rows)
    }
}

/// Returns the current maximum `Notification.Id` among `Type = 'toast'` rows at `src_db` (baseline
/// watermark before subscribing to DataSink).
pub fn max_toast_id_at(src_db: &Path) -> u32 {
    with_db_ro_at(src_db, |api, db| unsafe {
        let sql = c"SELECT COALESCE(MAX(Id), 0) FROM Notification WHERE Type = 'toast'";
        let mut stmt: *mut c_void = std::ptr::null_mut();
        let rc = (api.prepare_v2)(db, sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut());
        if rc != SQLITE_OK || stmt.is_null() {
            return Err(rc);
        }
        let step_rc = (api.step)(stmt);
        let res = if step_rc == SQLITE_ROW {
            let val = (api.column_int64)(stmt, 0).max(0) as u32;
            let done_rc = (api.step)(stmt);
            if done_rc == SQLITE_DONE {
                Ok(val)
            } else {
                Err(done_rc)
            }
        } else if step_rc == SQLITE_DONE {
            Ok(0)
        } else {
            Err(step_rc)
        };
        (api.finalize)(stmt);
        res
    })
    .unwrap_or(0)
}

/// Returns the current maximum `Notification.Id` among `Type = 'toast'` rows in the system
/// `wpndatabase.db`.
pub fn max_toast_id() -> u32 {
    default_wpndatabase_path()
        .map(|p| max_toast_id_at(&p))
        .unwrap_or(0)
}

/// Incremental query: returns up to `limit` toast rows with `Id > after_id` ordered by `Id ASC`.
pub fn toasts_since_at(src_db: &Path, after_id: u32, limit: usize) -> Vec<ToastRow> {
    let lim = limit.clamp(1, 256);
    let sql_with_parent = format!(
        "SELECT n.Id, n.HandlerId, COALESCE(h.PrimaryId, ''), COALESCE(h.ParentId, ''), \
         COALESCE(n.Payload, ''), COALESCE(n.[Tag], ''), COALESCE(n.[Group], ''), n.ArrivalTime \
         FROM Notification n \
         LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
         WHERE n.Id > {after_id} AND n.Type = 'toast' \
         ORDER BY n.Id ASC LIMIT {lim}"
    );
    let sql_minimal = format!(
        "SELECT n.Id, n.HandlerId, COALESCE(h.PrimaryId, ''), \
         COALESCE(n.Payload, ''), COALESCE(n.[Tag], ''), COALESCE(n.[Group], ''), n.ArrivalTime \
         FROM Notification n \
         LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
         WHERE n.Id > {after_id} AND n.Type = 'toast' \
         ORDER BY n.Id ASC LIMIT {lim}"
    );
    with_db_ro_at(src_db, |api, db| unsafe {
        query_toast_rows_sql(api, db, &sql_with_parent, &sql_minimal)
    })
    .unwrap_or_default()
}

/// Incremental query against the system `wpndatabase.db`.
pub fn toasts_since(after_id: u32, limit: usize) -> Vec<ToastRow> {
    default_wpndatabase_path()
        .map(|p| toasts_since_at(&p, after_id, limit))
        .unwrap_or_default()
}

/// Incremental query with Design D3 WAL visibility retry (`3 × 15 ms` when the initial read returns
/// empty immediately after a DataSink callback).
pub fn toasts_since_with_retry_at(src_db: &Path, after_id: u32, limit: usize) -> Vec<ToastRow> {
    for attempt in 0..=WAL_RETRY_COUNT {
        let rows = toasts_since_at(src_db, after_id, limit);
        if !rows.is_empty() {
            return rows;
        }
        if attempt < WAL_RETRY_COUNT {
            std::thread::sleep(WAL_RETRY_INTERVAL);
        }
    }
    Vec::new()
}

/// Incremental query with `3 × 15 ms` WAL retry against the system `wpndatabase.db`.
pub fn toasts_since_with_retry(after_id: u32, limit: usize) -> Vec<ToastRow> {
    default_wpndatabase_path()
        .map(|p| toasts_since_with_retry_at(&p, after_id, limit))
        .unwrap_or_default()
}

/// Exact single-ID toast lookup at `src_db`.
pub fn toast_by_id_at(src_db: &Path, id: u32) -> Option<ToastRow> {
    let sql_with_parent = format!(
        "SELECT n.Id, n.HandlerId, COALESCE(h.PrimaryId, ''), COALESCE(h.ParentId, ''), \
         COALESCE(n.Payload, ''), COALESCE(n.[Tag], ''), COALESCE(n.[Group], ''), n.ArrivalTime \
         FROM Notification n \
         LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
         WHERE n.Id = {id} AND n.Type = 'toast' LIMIT 1"
    );
    let sql_minimal = format!(
        "SELECT n.Id, n.HandlerId, COALESCE(h.PrimaryId, ''), \
         COALESCE(n.Payload, ''), COALESCE(n.[Tag], ''), COALESCE(n.[Group], ''), n.ArrivalTime \
         FROM Notification n \
         LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
         WHERE n.Id = {id} AND n.Type = 'toast' LIMIT 1"
    );
    with_db_ro_at(src_db, |api, db| unsafe {
        query_toast_rows_sql(api, db, &sql_with_parent, &sql_minimal)
    })
    .and_then(|mut rows| rows.drain(..).next())
}

/// Exact single-ID toast lookup against the system `wpndatabase.db`.
pub fn toast_by_id(id: u32) -> Option<ToastRow> {
    default_wpndatabase_path().and_then(|p| toast_by_id_at(&p, id))
}

/// Full summary query (`PrimaryId`, `ArrivalTime`) used by `shell_win32::badges` unread counters.
pub fn query_action_center_toasts_at(src_db: &Path) -> Vec<ActionCenterToast> {
    with_db_ro_at(src_db, |api, db| unsafe {
        let sql = c"SELECT nh.PrimaryId, n.ArrivalTime FROM Notification n JOIN NotificationHandler nh ON nh.RecordId = n.HandlerId WHERE n.Type = 'toast'";
        let mut stmt: *mut c_void = std::ptr::null_mut();
        let rc = (api.prepare_v2)(db, sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut());
        if rc != SQLITE_OK || stmt.is_null() {
            return Err(rc);
        }
        let mut out = Vec::new();
        let final_rc = loop {
            let step_rc = (api.step)(stmt);
            if step_rc == SQLITE_ROW {
                let app_id = read_utf8_col(api, stmt, 0).trim().to_ascii_lowercase();
                let arrival_time = (api.column_int64)(stmt, 1);
                if !app_id.is_empty() {
                    out.push(ActionCenterToast {
                        app_id,
                        arrival_time,
                    });
                }
            } else {
                break step_rc;
            }
        };
        (api.finalize)(stmt);
        if final_rc == SQLITE_DONE {
            Ok(out)
        } else {
            Err(final_rc)
        }
    })
    .unwrap_or_default()
}

/// Full summary query against the system `wpndatabase.db`.
pub fn query_action_center_toasts() -> Vec<ActionCenterToast> {
    default_wpndatabase_path()
        .map(|p| query_action_center_toasts_at(&p))
        .unwrap_or_default()
}

/// Full rich toast detail query (ordered newest first, excluding expired rows when `ExpiryTime`
/// exists) used for Notification Center initialization and `badges.rs` compatibility.
pub fn query_action_center_toast_details_at(
    src_db: &Path,
    max_items: usize,
) -> Vec<ActionCenterToastDetail> {
    if max_items == 0 {
        return Vec::new();
    }
    let now_ft = current_windows_filetime();
    let limit = max_items.min(200);
    let sql_with_expiry = format!(
        "SELECT n.Id, n.HandlerId, COALESCE(h.PrimaryId, ''), COALESCE(h.ParentId, ''), \
         COALESCE(n.Payload, ''), COALESCE(n.[Tag], ''), COALESCE(n.[Group], ''), n.ArrivalTime \
         FROM Notification n \
         JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
         WHERE n.Type = 'toast' AND (n.ExpiryTime IS NULL OR n.ExpiryTime = 0 OR n.ExpiryTime > {now_ft}) \
         ORDER BY n.ArrivalTime DESC LIMIT {limit}"
    );
    let sql_fallback = format!(
        "SELECT n.Id, n.HandlerId, COALESCE(h.PrimaryId, ''), \
         COALESCE(n.Payload, ''), COALESCE(n.[Tag], ''), COALESCE(n.[Group], ''), n.ArrivalTime \
         FROM Notification n \
         JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
         WHERE n.Type = 'toast' \
         ORDER BY n.ArrivalTime DESC LIMIT {limit}"
    );
    let rows = with_db_ro_at(src_db, |api, db| unsafe {
        query_toast_rows_sql(api, db, &sql_with_expiry, &sql_fallback)
    })
    .unwrap_or_default();

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let parsed = parse_toast_xml(&row.payload);
        let app_name = row
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| friendly_app_name_from_primary_id(&row.aumid));
        if parsed.title.is_empty() && parsed.body.is_empty() && app_name.is_empty() {
            continue;
        }
        let owner_hint = row.parent_id.as_deref().or(Some(row.aumid.as_str()));
        let logo_override_path = parsed
            .app_logo
            .as_deref()
            .and_then(|u| resolve_toast_icon_uri(u, owner_hint))
            .or_else(|| {
                row.handler_icon_uri
                    .as_deref()
                    .and_then(|u| resolve_toast_icon_uri(u, owner_hint))
            });
        let launch_arg = if !parsed.launch.is_empty() {
            parsed.launch
        } else {
            row.handler_launch_args.unwrap_or_default()
        };
        out.push(ActionCenterToastDetail {
            id: row.id,
            app_id: row.aumid,
            parent_id: row.parent_id,
            app_name,
            attribution: parsed.attribution,
            title: parsed.title,
            body: parsed.body,
            launch_arg,
            activation_type: parsed.activation_type,
            logo_override_path,
            arrival_time: row.arrival_time,
            arrival_unix_secs: filetime_to_unix_secs(row.arrival_time),
        });
    }
    out
}

/// Full rich toast detail query against the system `wpndatabase.db`.
pub fn query_action_center_toast_details(max_items: usize) -> Vec<ActionCenterToastDetail> {
    default_wpndatabase_path()
        .map(|p| query_action_center_toast_details_at(&p, max_items))
        .unwrap_or_default()
}

/// Registers this module's read-only queries into `shell_win32::badges` (idempotent once-init) so
/// any remaining callers of `shell_win32::query_action_center_toasts*` use the single SQLite
/// implementation here.
pub fn install_badges_db_hooks() {
    BADGES_HOOKS_INIT.call_once(|| {
        shell_win32::badges::register_action_center_toast_reader(Some(query_action_center_toasts));
        shell_win32::badges::register_action_center_toast_detail_reader(Some(
            query_action_center_toast_details,
        ));
    });
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;

    struct TestDbDir {
        dir: PathBuf,
        snap_dir: PathBuf,
        db_path: PathBuf,
    }

    impl TestDbDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(1);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rune-wpndb-test-{}-{n}-{label}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let snap_dir = dir.join("snaps");
            std::fs::create_dir_all(&snap_dir).expect("create test db dirs");
            let db_path = dir.join("wpndatabase.db");
            Self {
                dir,
                snap_dir,
                db_path,
            }
        }
    }

    impl Drop for TestDbDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    unsafe fn exec_sql(api: &WinSqliteApi, db: *mut c_void, sql: &str) {
        let exec = api.exec.expect("winsqlite3.dll must export sqlite3_exec");
        let c_sql = CString::new(sql).expect("valid sql");
        let rc = unsafe {
            exec(
                db,
                c_sql.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, SQLITE_OK, "sqlite3_exec failed for `{sql}` with rc={rc}");
    }

    fn seed_test_wpn_db(path: &Path) {
        let api = winsqlite_api().expect("winsqlite3.dll must be available on Windows 11");
        let c_path = CString::new(path.to_string_lossy().as_bytes()).unwrap();
        let mut db: *mut c_void = std::ptr::null_mut();
        unsafe {
            let rc = (api.open_v2)(
                c_path.as_ptr(),
                &mut db,
                SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE,
                std::ptr::null(),
            );
            assert_eq!(rc, SQLITE_OK);
            assert!(!db.is_null());

            let future_expiry = current_windows_filetime() + 3_600_000_000_000;
            exec_sql(
                api,
                db,
                "CREATE TABLE NotificationHandler (RecordId INTEGER PRIMARY KEY, PrimaryId TEXT, ParentId TEXT); \
                 CREATE TABLE HandlerAssets (HandlerId INTEGER, AssetKey TEXT, AssetValue TEXT); \
                 CREATE TABLE Notification (Id INTEGER PRIMARY KEY, HandlerId INTEGER, Type TEXT, Payload BLOB, [Tag] TEXT, [Group] TEXT, ArrivalTime INTEGER, ExpiryTime INTEGER);",
            );
            exec_sql(
                api,
                db,
                "INSERT INTO NotificationHandler (RecordId, PrimaryId, ParentId) VALUES \
                 (1, 'com.tinyspeck.slackdesktop', ''), \
                 (2, 'EdgeWebSite_1', 'Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!App');",
            );
            exec_sql(
                api,
                db,
                "INSERT INTO HandlerAssets (HandlerId, AssetKey, AssetValue) VALUES \
                 (2, 'DisplayName', 'GitHub Alerts'), \
                 (2, 'LaunchArgs', 'https://github.com/notifications');",
            );
            let insert_notifs = format!(
                "INSERT INTO Notification (Id, HandlerId, Type, Payload, [Tag], [Group], ArrivalTime, ExpiryTime) VALUES \
                 (10, 1, 'toast', '<toast launch=\"slack://open\"><visual><binding template=\"ToastGeneric\"><text>Slack</text><text>Hello #10</text></binding></visual></toast>', 't10', 'g1', 133500000000000000, {future_expiry}), \
                 (11, 1, 'badge', '<badge value=\"3\"/>', '', '', 133500000010000000, {future_expiry}), \
                 (12, 2, 'toast', '<toast><visual><binding template=\"ToastText02\"><text id=\"1\">PR Merged</text><text id=\"2\">#42 landed</text></binding></visual></toast>', 't12', 'g2', 133500000020000000, {future_expiry});"
            );
            exec_sql(api, db, &insert_notifs);
            (api.close)(db);
        }
    }

    #[test]
    fn direct_readonly_fast_path_queries_incrementally_without_creating_temp_snapshots() {
        let env = TestDbDir::new("direct");
        seed_test_wpn_db(&env.db_path);

        assert_eq!(max_toast_id_at(&env.db_path), 12);

        // Incremental query: Id > 10 must return ONLY toast #12 (skipping badge #11 and #10).
        let (rows, path_used) = with_db_ro_at_impl(
            &env.db_path,
            &env.snap_dir,
            DirectOpenPolicy::Normal {
                busy_timeout_ms: DIRECT_BUSY_TIMEOUT_MS,
            },
            |api, db| unsafe {
                query_toast_rows_sql(
                    api,
                    db,
                    "SELECT n.Id, n.HandlerId, COALESCE(h.PrimaryId, ''), COALESCE(h.ParentId, ''), \
                     COALESCE(n.Payload, ''), COALESCE(n.[Tag], ''), COALESCE(n.[Group], ''), n.ArrivalTime \
                     FROM Notification n LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
                     WHERE n.Id > 10 AND n.Type = 'toast' ORDER BY n.Id ASC LIMIT 32",
                    "SELECT n.Id, n.HandlerId, COALESCE(h.PrimaryId, ''), \
                     COALESCE(n.Payload, ''), COALESCE(n.[Tag], ''), COALESCE(n.[Group], ''), n.ArrivalTime \
                     FROM Notification n LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
                     WHERE n.Id > 10 AND n.Type = 'toast' ORDER BY n.Id ASC LIMIT 32",
                )
            },
        )
        .expect("direct read-only query should succeed");

        assert_eq!(path_used, QueryPathUsed::DirectReadOnly);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, 12);
        assert_eq!(rows[0].aumid, "EdgeWebSite_1");
        assert_eq!(
            rows[0].parent_id.as_deref(),
            Some("Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!App")
        );
        assert_eq!(rows[0].display_name.as_deref(), Some("GitHub Alerts"));
        assert_eq!(
            rows[0].handler_launch_args.as_deref(),
            Some("https://github.com/notifications")
        );
        assert_eq!(rows[0].tag, "t12");
        assert_eq!(rows[0].group, "g2");

        // Zero temp snapshot files generated on the fast path.
        let snap_entries = std::fs::read_dir(&env.snap_dir).unwrap().count();
        assert_eq!(snap_entries, 0, "fast path must not write snapshot files");

        // Also validate exact single-ID lookup and full Action Center detail queries.
        let single = toast_by_id_at(&env.db_path, 10).expect("toast #10 exists");
        assert_eq!(single.aumid, "com.tinyspeck.slackdesktop");
        assert!(toast_by_id_at(&env.db_path, 11).is_none(), "badge #11 must not match toast query");

        let summaries = query_action_center_toasts_at(&env.db_path);
        assert_eq!(summaries.len(), 2);

        let details = query_action_center_toast_details_at(&env.db_path, 10);
        assert_eq!(details.len(), 2);
        assert_eq!(details[0].id, 12);
        assert_eq!(details[0].app_name, "GitHub Alerts");
        assert_eq!(details[0].title, "PR Merged");
        assert_eq!(details[0].launch_arg, "https://github.com/notifications");
    }

    #[test]
    fn falls_back_to_temp_snapshot_on_lock_or_direct_open_failure_and_cleans_up() {
        let env = TestDbDir::new("fallback");
        seed_test_wpn_db(&env.db_path);

        // Case A: Simulate direct open failure -> must transparently read from temp snapshot.
        let (rows_a, path_a) = with_db_ro_at_impl(
            &env.db_path,
            &env.snap_dir,
            DirectOpenPolicy::ForceDirectFailure,
            |api, db| unsafe {
                query_toast_rows_sql(
                    api,
                    db,
                    "SELECT n.Id, n.HandlerId, COALESCE(h.PrimaryId, ''), COALESCE(h.ParentId, ''), \
                     COALESCE(n.Payload, ''), COALESCE(n.[Tag], ''), COALESCE(n.[Group], ''), n.ArrivalTime \
                     FROM Notification n LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
                     WHERE n.Id > 0 AND n.Type = 'toast' ORDER BY n.Id ASC LIMIT 32",
                    "SELECT n.Id, n.HandlerId, COALESCE(h.PrimaryId, ''), \
                     COALESCE(n.Payload, ''), COALESCE(n.[Tag], ''), COALESCE(n.[Group], ''), n.ArrivalTime \
                     FROM Notification n LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
                     WHERE n.Id > 0 AND n.Type = 'toast' ORDER BY n.Id ASC LIMIT 32",
                )
            },
        )
        .expect("snapshot fallback must succeed when direct open fails");
        assert_eq!(path_a, QueryPathUsed::TempSnapshotFallback);
        assert_eq!(rows_a.len(), 2);
        assert_eq!(rows_a[0].id, 10);
        assert_eq!(rows_a[1].id, 12);
        assert_eq!(
            std::fs::read_dir(&env.snap_dir).unwrap().count(),
            0,
            "TempDbFiles::drop must clean up snapshot files"
        );

        // Case B: Hold a real SQLite EXCLUSIVE lock on another connection -> direct RO gets
        // SQLITE_BUSY and falls back cleanly to snapshot copy!
        let api = winsqlite_api().unwrap();
        let c_path = CString::new(env.db_path.to_string_lossy().as_bytes()).unwrap();
        let mut lock_db: *mut c_void = std::ptr::null_mut();
        unsafe {
            assert_eq!(
                (api.open_v2)(
                    c_path.as_ptr(),
                    &mut lock_db,
                    SQLITE_OPEN_READWRITE,
                    std::ptr::null()
                ),
                SQLITE_OK
            );
            exec_sql(api, lock_db, "BEGIN EXCLUSIVE;");
        }

        let (rows_b, path_b) = with_db_ro_at_impl(
            &env.db_path,
            &env.snap_dir,
            DirectOpenPolicy::Normal { busy_timeout_ms: 5 },
            |api, db| unsafe {
                query_toast_rows_sql(
                    api,
                    db,
                    "SELECT n.Id, n.HandlerId, COALESCE(h.PrimaryId, ''), COALESCE(h.ParentId, ''), \
                     COALESCE(n.Payload, ''), COALESCE(n.[Tag], ''), COALESCE(n.[Group], ''), n.ArrivalTime \
                     FROM Notification n LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
                     WHERE n.Id > 0 AND n.Type = 'toast' ORDER BY n.Id ASC LIMIT 32",
                    "SELECT n.Id, n.HandlerId, COALESCE(h.PrimaryId, ''), \
                     COALESCE(n.Payload, ''), COALESCE(n.[Tag], ''), COALESCE(n.[Group], ''), n.ArrivalTime \
                     FROM Notification n LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
                     WHERE n.Id > 0 AND n.Type = 'toast' ORDER BY n.Id ASC LIMIT 32",
                )
            },
        )
        .expect("locked DB must fall back to snapshot copy cleanly");

        unsafe {
            exec_sql(api, lock_db, "ROLLBACK;");
            (api.close)(lock_db);
        }

        assert_eq!(path_b, QueryPathUsed::TempSnapshotFallback);
        assert_eq!(rows_b.len(), 2);
        assert_eq!(
            std::fs::read_dir(&env.snap_dir).unwrap().count(),
            0,
            "TempDbFiles::drop must clean up snapshot files after lock fallback"
        );
    }

    #[test]
    fn missing_database_returns_empty_gracefully() {
        let missing = std::env::temp_dir().join("rune-wpndb-does-not-exist-99999.db");
        assert_eq!(max_toast_id_at(&missing), 0);
        assert!(toasts_since_at(&missing, 0, 32).is_empty());
        assert!(toast_by_id_at(&missing, 1).is_none());
        assert!(query_action_center_toasts_at(&missing).is_empty());
        assert!(query_action_center_toast_details_at(&missing, 10).is_empty());
    }
}
