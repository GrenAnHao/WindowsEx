use super::*;
use crate::protocol::{NIM_ADD, NIM_DELETE, NIM_SETVERSION};

fn make_event(dw_message: u32, uid: u32) -> TapNotifyIcon {
    TapNotifyIcon {
        dw_message,
        uid,
        owner_hwnd: 0x1000,
        u_flags: 0,
        u_callback_message: 0,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: 0,
        dw_info_flags: 0,
        guid: None,
        icon_width: 0,
        icon_height: 0,
        tip: String::new(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: None,
    }
}

#[test]
fn bounded_queue_256_evicts_oldest_modify_before_add_delete_and_never_blocks() {
    let q = EventQueue::new();
    assert!(q.try_push(make_event(NIM_ADD, 1)));
    assert!(q.try_push(make_event(NIM_MODIFY, 2)));
    assert!(q.try_push(make_event(NIM_SETVERSION, 3)));
    for uid in 4..=(QUEUE_CAPACITY as u32) {
        assert!(q.try_push(make_event(NIM_MODIFY, uid)));
    }
    assert_eq!(q.dropped_count(), 0);

    // 257th push must NOT block; it must evict the oldest NIM_MODIFY (uid=2), keeping
    // NIM_ADD (uid=1) and NIM_SETVERSION (uid=3).
    assert!(q.try_push(make_event(NIM_DELETE, 999)));
    assert_eq!(q.dropped_count(), 1);

    let mut popped = Vec::with_capacity(QUEUE_CAPACITY);
    for _ in 0..QUEUE_CAPACITY {
        match q.pop_blocking() {
            QueuePop::Item(ev) => popped.push((ev.dw_message, ev.uid)),
            QueuePop::Stopped(_) => panic!("unexpected stop"),
        }
    }
    assert_eq!(popped.len(), QUEUE_CAPACITY);
    assert_eq!(popped[0], (NIM_ADD, 1), "NIM_ADD must be preserved");
    assert_eq!(
        popped[1],
        (NIM_SETVERSION, 3),
        "oldest NIM_MODIFY (uid=2) should be evicted first"
    );
    assert_eq!(
        popped[QUEUE_CAPACITY - 1],
        (NIM_DELETE, 999),
        "newest event must be enqueued"
    );
}

#[test]
fn bounded_queue_evicts_front_when_no_modify_present_and_stops_cleanly() {
    let q = EventQueue::new();
    for uid in 1..=(QUEUE_CAPACITY as u32) {
        assert!(q.try_push(make_event(NIM_ADD, uid)));
    }
    // Full of NIM_ADD: overflow evicts front (uid=1) without blocking.
    assert!(q.try_push(make_event(NIM_ADD, 999)));
    assert_eq!(q.dropped_count(), 1);

    match q.pop_blocking() {
        QueuePop::Item(first) => assert_eq!(first.uid, 2),
        QueuePop::Stopped(_) => panic!("unexpected stop"),
    }

    q.stop(DetachReason::HostStopEvent);
    assert!(!q.try_push(make_event(NIM_ADD, 1000)));
    match q.pop_blocking() {
        QueuePop::Stopped(Some(DetachReason::HostStopEvent)) => {}
        _ => panic!("expected Stopped(HostStopEvent)"),
    }
}

fn make_icon_modify(uid: u32, rgba: Option<Vec<u8>>, tip: &str) -> TapNotifyIcon {
    let (w, h) = match rgba.as_ref() {
        Some(buf) => {
            debug_assert_eq!(buf.len(), 16);
            (2, 2)
        }
        None => (0, 0),
    };
    TapNotifyIcon {
        dw_message: NIM_MODIFY,
        uid,
        owner_hwnd: 0x2000,
        u_flags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
        u_callback_message: 0x0501,
        dw_state: 0,
        dw_state_mask: 0,
        u_timeout_or_version: 0,
        dw_info_flags: 0,
        guid: None,
        icon_width: w,
        icon_height: h,
        tip: tip.to_string(),
        info: String::new(),
        info_title: String::new(),
        icon_rgba: rgba,
    }
}

#[test]
fn slot_deduper_suppresses_identical_ticks_and_strips_unchanged_icon_rgba() {
    let mut deduper = SlotDeduper::new();
    let red = vec![255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255];

    let mut add = make_icon_modify(1, Some(red.clone()), "CPU 10%");
    add.dw_message = NIM_ADD;
    assert!(deduper.filter_outbound(add).is_some());

    // Identical 1 Hz tick -> suppressed completely.
    let dup = make_icon_modify(1, Some(red.clone()), "CPU 10%");
    assert!(deduper.filter_outbound(dup).is_none());

    // Tooltip changed while icon is identical -> strips NIF_ICON + pixels, preserves tip.
    let tip_only = make_icon_modify(1, Some(red.clone()), "CPU 11%");
    let filtered = deduper
        .filter_outbound(tip_only)
        .expect("tip change must emit");
    assert_eq!(filtered.u_flags & NIF_ICON, 0);
    assert_eq!(filtered.u_flags & NIF_TIP, NIF_TIP);
    assert_eq!(filtered.u_flags & NIF_MESSAGE, 0);
    assert!(filtered.icon_rgba.is_none());
    assert_eq!(filtered.icon_width, 0);
    assert_eq!(filtered.icon_height, 0);
    assert_eq!(filtered.tip, "CPU 11%");
}

#[test]
fn slot_deduper_preserves_blink_transitions_balloons_and_delete_resets() {
    let mut deduper = SlotDeduper::new();
    let red = vec![255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255];

    // First NIM_MODIFY for pre-existing tray icon hydrates full state.
    let first = make_icon_modify(7, Some(red.clone()), "WeChat");
    assert!(deduper.filter_outbound(first).is_some());

    // Visible -> Blank blink-off keeps NIF_ICON + None.
    let mut blank = make_icon_modify(7, None, "WeChat");
    blank.u_flags = NIF_ICON | NIF_TIP;
    let out_blank = deduper
        .filter_outbound(blank.clone())
        .expect("Visible->Blank must emit");
    assert_eq!(out_blank.u_flags & NIF_ICON, NIF_ICON);
    assert!(out_blank.icon_rgba.is_none());
    assert_eq!(out_blank.u_flags & NIF_TIP, 0);

    // Repeat Blank -> suppressed.
    assert!(deduper.filter_outbound(blank).is_none());

    // Blank -> Visible restores full pixels.
    let mut back = make_icon_modify(7, Some(red.clone()), "WeChat");
    back.u_flags = NIF_ICON | NIF_TIP;
    let out_back = deduper.filter_outbound(back).expect("Blank->Visible must emit");
    assert_eq!(out_back.u_flags & NIF_ICON, NIF_ICON);
    assert_eq!(out_back.icon_rgba.as_deref(), Some(red.as_slice()));

    // Balloon notifications (including empty withdraw) must never be dropped.
    let mut balloon = make_icon_modify(7, Some(red.clone()), "WeChat");
    balloon.u_flags = NIF_INFO;
    balloon.info = "New message".to_string();
    balloon.info_title = "WeChat".to_string();
    let out_balloon = deduper.filter_outbound(balloon).expect("NIF_INFO must pass");
    assert_eq!(out_balloon.u_flags & NIF_INFO, NIF_INFO);

    let mut withdraw = make_icon_modify(7, None, "WeChat");
    withdraw.u_flags = NIF_INFO;
    assert!(
        deduper.filter_outbound(withdraw).is_some(),
        "empty-body NIF_INFO withdraw must pass"
    );

    // NIM_SETFOCUS is always dropped.
    let mut focus = make_event(NIM_SETFOCUS, 7);
    focus.owner_hwnd = 0x2000;
    assert!(deduper.filter_outbound(focus).is_none());

    // NIM_DELETE clears cache so next NIM_MODIFY sends full state again.
    let mut del = make_event(NIM_DELETE, 7);
    del.owner_hwnd = 0x2000;
    assert!(deduper.filter_outbound(del).is_some());

    let rehydrate = make_icon_modify(7, Some(red.clone()), "WeChat");
    let out_rehydrate = deduper
        .filter_outbound(rehydrate)
        .expect("post-delete NIM_MODIFY must send full icon");
    assert_eq!(out_rehydrate.u_flags & NIF_ICON, NIF_ICON);
    assert_eq!(out_rehydrate.icon_rgba.as_deref(), Some(red.as_slice()));
}
