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
