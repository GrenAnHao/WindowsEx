use std::mem::size_of;

use super::wpn_com_iface::{
    INotificationControllerDataSink_Vtbl, INotificationController_Vtbl,
};
use super::*;

#[test]
fn com_interface_iids_and_vtable_slot_counts_match_win11_26200() {
    assert_eq!(
        INotificationController::IID,
        GUID::from_u128(0x2537_D644_8C2F_4449_B8B6_1092_8822_630C)
    );
    assert_eq!(
        INotificationControllerDataSink::IID,
        GUID::from_u128(0x13C6_456C_C8EB_4F83_91B8_9D42_5F54_6210)
    );
    // 3 IUnknown + 6 business slots = 9 pointers through UnregisterSink.
    assert_eq!(
        size_of::<INotificationController_Vtbl>(),
        9 * size_of::<usize>()
    );
    // 3 IUnknown + 3 callback slots = 6 pointers.
    assert_eq!(
        size_of::<INotificationControllerDataSink_Vtbl>(),
        6 * size_of::<usize>()
    );
}

#[test]
fn data_sink_callback_emits_hint_for_single_and_none_for_batch_delete() {
    let (tx, rx) = mpsc::channel();
    let sink: INotificationControllerDataSink = DataSinkCallback {
        tx: Mutex::new(tx),
    }
    .into();

    let id_w: Vec<u16> = "564\0".encode_utf16().collect();
    let entry_ptr: *const u16 = id_w.as_ptr();
    let items_ptr = (&entry_ptr as *const *const u16).cast::<c_void>();

    unsafe {
        assert_eq!(
            wpn_com_iface::call_notifications_added(&sink, 1, items_ptr, 1),
            S_OK
        );
        assert_eq!(
            wpn_com_iface::call_notifications_updated(&sink, 1, items_ptr, 1),
            S_OK
        );
        assert_eq!(
            wpn_com_iface::call_notifications_deleted(&sink, 1, items_ptr, 1),
            S_OK
        );
        // Batch clear (count > 1) MUST emit Deleted(None) without reading items.
        assert_eq!(
            wpn_com_iface::call_notifications_deleted(&sink, 1, std::ptr::null(), 3),
            S_OK
        );
    }

    assert_eq!(rx.try_recv().unwrap(), RawEvent::Added(Some(564)));
    assert_eq!(rx.try_recv().unwrap(), RawEvent::Updated(Some(564)));
    assert_eq!(rx.try_recv().unwrap(), RawEvent::Deleted(Some(564)));
    assert_eq!(rx.try_recv().unwrap(), RawEvent::Deleted(None));
}

#[test]
fn self_removed_tracker_filters_loopback_expires_and_rolls_back_on_error() {
    let mut tracker = SelfRemovedTracker::new(Duration::from_secs(10), 4);
    let t0 = Instant::now();

    tracker.mark_pending_at(100, t0);
    assert!(tracker.consume_if_self_removed_at(100, t0 + Duration::from_secs(1)));
    // Second deletion of the same id is NOT swallowed once consumed.
    assert!(!tracker.consume_if_self_removed_at(100, t0 + Duration::from_secs(2)));
    // Unrelated deletion passes through.
    assert!(!tracker.consume_if_self_removed_at(200, t0 + Duration::from_secs(2)));

    // Unmark on RemoveNotification failure allows real deletions through.
    tracker.mark_pending_at(300, t0);
    tracker.unmark(300);
    assert!(!tracker.consume_if_self_removed_at(300, t0 + Duration::from_secs(1)));

    // Expired entries are pruned cleanly.
    tracker.mark_pending_at(400, t0);
    assert!(!tracker.consume_if_self_removed_at(400, t0 + Duration::from_secs(11)));
}

fn make_test_toast_row(id: u32, title: &str, body: &str) -> ToastRow {
    ToastRow {
        id,
        handler_id: 1,
        aumid: "com.test.wpn".into(),
        parent_id: None,
        payload: format!(
            "<toast><visual><binding template=\"ToastGeneric\"><text>{title}</text><text>{body}</text></binding></visual></toast>"
        ),
        tag: format!("tag-{id}"),
        group: String::new(),
        arrival_time: 0,
        display_name: Some("TestApp".into()),
        handler_icon_uri: None,
        handler_launch_args: None,
    }
}

#[test]
fn wal_watchdog_grace_window_preserves_datasink_when_added_arrives_within_30ms() {
    let mode = Arc::new(AtomicU8::new(MODE_DATASINK));
    let (raw_tx, raw_rx) = mpsc::channel();
    let db_rows = Arc::new(Mutex::new(vec![make_test_toast_row(101, "live-2", "Burst body")]));
    let emitted = Arc::new(Mutex::new(Vec::<WpnEvent>::new()));

    let mode_worker = Arc::clone(&mode);
    let db_since = Arc::clone(&db_rows);
    let db_retry = Arc::clone(&db_rows);
    let db_by_id = Arc::clone(&db_rows);
    let emitted_worker = Arc::clone(&emitted);

    let started = Instant::now();
    let worker = thread::spawn(move || {
        let runner = DispatchRunner {
            mode: &mode_worker,
            last_id: 100,
            seen: HashSet::new(),
            remove_native_after_read: false,
            self_removed: SelfRemovedTracker::new(SELF_REMOVED_TTL, SELF_REMOVED_MAX_ENTRIES),
            wal_grace: WAL_WATCHDOG_DATASINK_GRACE,
            toasts_since: move |since: u32, _: usize| {
                db_since
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|r| r.id > since)
                    .cloned()
                    .collect()
            },
            toasts_since_retry: move |since: u32, _: usize| {
                db_retry
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|r| r.id > since)
                    .cloned()
                    .collect()
            },
            toast_by_id: move |id: u32| {
                db_by_id
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|r| r.id == id)
                    .cloned()
            },
            remove_native: |_: u32, _: &mut SelfRemovedTracker| {},
            on_event: move |ev: WpnEvent| {
                emitted_worker.lock().unwrap().push(ev);
            },
        };
        runner.run(&raw_rx);
    });

    // WAL debounce expires right before DataSink's in-flight LRPC Added arrives 30 ms later.
    raw_tx.send(RawEvent::WalActivity).unwrap();
    thread::sleep(Duration::from_millis(30));
    raw_tx.send(RawEvent::Added(Some(101))).unwrap();
    raw_tx.send(RawEvent::Shutdown).unwrap();
    worker.join().unwrap();

    let elapsed = started.elapsed();
    assert_eq!(
        load_mode(&mode),
        WpnSourceMode::DataSink,
        "in-flight DataSink Added within grace window must NOT downgrade to DirectoryFallback"
    );
    assert!(
        elapsed < Duration::from_millis(160),
        "receiving Added should exit the 180ms grace window immediately (elapsed={elapsed:?})"
    );
    let events = emitted.lock().unwrap();
    assert_eq!(events.len(), 1);
    match &events[0] {
        WpnEvent::Added(n) => {
            assert_eq!(n.id, 101);
            assert_eq!(n.title, "live-2");
            assert_eq!(n.body, "Burst body");
        }
        other => panic!("expected WpnEvent::Added(101), got {other:?}"),
    }
}

#[test]
fn wal_watchdog_switches_to_directory_fallback_after_silent_grace_timeout() {
    let mode = Arc::new(AtomicU8::new(MODE_DATASINK));
    let (raw_tx, raw_rx) = mpsc::channel();
    let (ev_tx, ev_rx) = mpsc::sync_channel::<WpnEvent>(4);
    let db_rows = Arc::new(Mutex::new(vec![make_test_toast_row(102, "zombie", "Missed by DataSink")]));

    let mode_worker = Arc::clone(&mode);
    let db_since = Arc::clone(&db_rows);
    let db_retry = Arc::clone(&db_rows);
    let db_by_id = Arc::clone(&db_rows);

    let started = Instant::now();
    let worker = thread::spawn(move || {
        let mut self_removed =
            SelfRemovedTracker::new(SELF_REMOVED_TTL, SELF_REMOVED_MAX_ENTRIES);
        // Simulate a pending self-removed loopback Deleted for prior notification 100.
        self_removed.mark_pending_at(100, Instant::now());
        let runner = DispatchRunner {
            mode: &mode_worker,
            last_id: 100,
            seen: HashSet::new(),
            remove_native_after_read: false,
            self_removed,
            wal_grace: WAL_WATCHDOG_DATASINK_GRACE,
            toasts_since: move |since: u32, _: usize| {
                db_since
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|r| r.id > since)
                    .cloned()
                    .collect()
            },
            toasts_since_retry: move |since: u32, _: usize| {
                db_retry
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|r| r.id > since)
                    .cloned()
                    .collect()
            },
            toast_by_id: move |id: u32| {
                db_by_id
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|r| r.id == id)
                    .cloned()
            },
            remove_native: |_: u32, _: &mut SelfRemovedTracker| {},
            on_event: move |ev: WpnEvent| {
                let _ = ev_tx.send(ev);
            },
        };
        runner.run(&raw_rx);
    });

    // WAL fires and only a loopback Deleted(100) arrives; DataSink never delivers Added(102).
    raw_tx.send(RawEvent::WalActivity).unwrap();
    thread::sleep(Duration::from_millis(20));
    raw_tx.send(RawEvent::Deleted(Some(100))).unwrap();

    let caught = ev_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("watchdog must catch missed toast after 180ms grace window");
    let elapsed = started.elapsed();

    assert!(
        elapsed >= Duration::from_millis(150),
        "watchdog must wait the grace window before downgrading (elapsed={elapsed:?})"
    );
    assert_eq!(
        load_mode(&mode),
        WpnSourceMode::DirectoryFallback,
        "silent DataSink past grace timeout must switch to DirectoryFallback"
    );
    match caught {
        WpnEvent::Added(n) => {
            assert_eq!(n.id, 102);
            assert_eq!(n.title, "zombie");
        }
        other => panic!("expected WpnEvent::Added(102), got {other:?}"),
    }

    raw_tx.send(RawEvent::Shutdown).unwrap();
    worker.join().unwrap();
}

#[test]
fn wal_watchdog_ignores_benign_wal_activity_without_waiting_or_downgrading() {
    let mode = Arc::new(AtomicU8::new(MODE_DATASINK));
    let (raw_tx, raw_rx) = mpsc::channel();
    let emitted = Arc::new(Mutex::new(Vec::<WpnEvent>::new()));

    let mode_worker = Arc::clone(&mode);
    let emitted_worker = Arc::clone(&emitted);

    let started = Instant::now();
    let worker = thread::spawn(move || {
        let runner = DispatchRunner {
            mode: &mode_worker,
            last_id: 100,
            seen: HashSet::new(),
            remove_native_after_read: false,
            self_removed: SelfRemovedTracker::new(SELF_REMOVED_TTL, SELF_REMOVED_MAX_ENTRIES),
            wal_grace: WAL_WATCHDOG_DATASINK_GRACE,
            toasts_since: |_: u32, _: usize| Vec::new(),
            toasts_since_retry: |_: u32, _: usize| Vec::new(),
            toast_by_id: |_: u32| None,
            remove_native: |_: u32, _: &mut SelfRemovedTracker| {},
            on_event: move |ev: WpnEvent| {
                emitted_worker.lock().unwrap().push(ev);
            },
        };
        runner.run(&raw_rx);
    });

    raw_tx.send(RawEvent::WalActivity).unwrap();
    raw_tx.send(RawEvent::Shutdown).unwrap();
    worker.join().unwrap();

    assert_eq!(load_mode(&mode), WpnSourceMode::DataSink);
    assert!(emitted.lock().unwrap().is_empty());
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "benign WAL activity with 0 pending rows should skip the 180ms grace wait"
    );
}
