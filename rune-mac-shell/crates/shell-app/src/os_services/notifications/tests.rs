use std::collections::{HashMap, HashSet};

use super::*;

#[test]
fn notification_text_collapses_newlines_and_live_read_degrades_safely() {
    assert_eq!(
        split_title_and_body(&[
            "  Mail  ".to_string(),
            "  Hello\r\n  World  ".to_string(),
            String::new(),
            "Third line".to_string(),
        ]),
        ("Mail".to_string(), "Hello World · Third line".to_string())
    );
    assert_eq!(
        split_title_and_body(&["Only Title".to_string()]),
        ("Only Title".to_string(), String::new())
    );
    assert!(looks_like_activation_uri(
        "ntqq-notification://externalCommand?subcmd=openExternalWindow"
    ));
    assert!(looks_like_activation_uri("https://127.0.0.1:8080/chat"));
    assert!(!looks_like_activation_uri(r"C:\Program Files\App\app.exe"));
    assert!(!looks_like_activation_uri(r#"{"action":"view"}"#));

    // Unpackaged test process must gracefully degrade without panicking.
    let snap = read_system_notifications_snapshot_on_mta();
    assert!(snap.items.len() <= MAX_NOTIFICATION_ITEMS);
}

#[test]
fn dismiss_store_prevents_clear_all_and_group_bounce_back_and_persists_roundtrip() {
    let tmp = std::env::temp_dir().join(format!(
        "rune-notif-dismiss-{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&tmp);

    let mut store = NotificationDismissStore::load_or_init_at(tmp.clone());
    let future_ft = current_windows_filetime() + 60_000_000_000;

    // 1. Single dismiss
    store.dismiss_one(42);
    assert!(store.is_dismissed(42, "app.a", future_ft));
    assert!(!store.is_dismissed(43, "app.a", future_ft));

    // 2. Group dismiss blocks older/same-timestamp group items but spares other groups
    store.dismiss_group("electron.app.antigravity", &[101, 102], future_ft);
    assert!(store.is_dismissed(101, "electron.app.antigravity", future_ft));
    assert!(store.is_dismissed(999, "electron.app.antigravity", future_ft));
    assert!(!store.is_dismissed(999, "electron.app.antigravity", future_ft + 10));
    assert!(!store.is_dismissed(200, "qq", future_ft));

    // 3. Clear All blocks ALL existing items (even with future timestamps) and persists to disk
    store.clear_all(&[200, 201], future_ft + 100);
    assert!(store.is_dismissed(200, "qq", future_ft + 100));
    assert!(store.is_dismissed(555, "edge", future_ft + 50));
    assert!(!store.is_dismissed(556, "edge", future_ft + 200));

    // 4. Reload from disk confirms zero bounce-back across restarts
    let reloaded = NotificationDismissStore::load_or_init_at(tmp.clone());
    assert!(reloaded.is_dismissed(42, "app.a", future_ft));
    assert!(reloaded.is_dismissed(200, "qq", future_ft + 100));
    assert!(!reloaded.is_dismissed(556, "edge", future_ft + 200));

    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn wpn_event_reducer_handles_added_updated_tag_dedup_and_deleted_none() {
    use super::super::wpn::{WpnEvent, WpnNotification};

    let mut items = Vec::new();
    let mut tags = HashMap::new();
    let mut owned = HashSet::new();

    let n1 = WpnNotification {
        id: 101,
        aumid: "com.tinyspeck.slackdesktop".into(),
        app_name: "Slack".into(),
        title: "Alice".into(),
        body: "Ping 1".into(),
        tag: "dm-alice".into(),
        arrival_time: 133_500_000_000_000_000,
        arrival_unix_secs: 1_705_552_000,
        ..WpnNotification::default()
    };
    assert!(apply_wpn_event_to_history(
        &mut items,
        &mut tags,
        &mut owned,
        &WpnEvent::Added(n1),
        None,
        true,
    ));
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, 101);
    assert_eq!(items[0].body, "Ping 1");

    // Same `(aumid, tag)` with newer id refreshes in-place instead of duplicating.
    let n1_update = WpnNotification {
        id: 102,
        aumid: "com.tinyspeck.slackdesktop".into(),
        app_name: "Slack".into(),
        title: "Alice".into(),
        body: "Ping 2 (updated)".into(),
        tag: "dm-alice".into(),
        arrival_time: 133_500_000_010_000_000,
        arrival_unix_secs: 1_705_552_001,
        ..WpnNotification::default()
    };
    assert!(apply_wpn_event_to_history(
        &mut items,
        &mut tags,
        &mut owned,
        &WpnEvent::Updated(n1_update),
        None,
        true,
    ));
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, 102);
    assert_eq!(items[0].body, "Ping 2 (updated)");

    // Add a second notification that was NOT removed from native DB (`removed_from_native = false`).
    let n2 = WpnNotification {
        id: 200,
        aumid: "QQ".into(),
        app_name: "QQ".into(),
        title: "Group".into(),
        body: "Hello".into(),
        arrival_time: 133_500_000_020_000_000,
        arrival_unix_secs: 1_705_552_002,
        ..WpnNotification::default()
    };
    assert!(apply_wpn_event_to_history(
        &mut items,
        &mut tags,
        &mut owned,
        &WpnEvent::Added(n2),
        None,
        false,
    ));
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].id, 200);

    // Batch clear `Deleted(None)` clears non-owned native item #200 while preserving shell-owned #102.
    assert!(apply_wpn_event_to_history(
        &mut items,
        &mut tags,
        &mut owned,
        &WpnEvent::Deleted(None),
        None,
        true,
    ));
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, 102);

    // Explicit `Deleted(Some(102))` removes #102 cleanly.
    assert!(apply_wpn_event_to_history(
        &mut items,
        &mut tags,
        &mut owned,
        &WpnEvent::Deleted(Some(102)),
        None,
        true,
    ));
    assert!(items.is_empty());
}
