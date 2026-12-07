//! Shell-owned in-memory WPN history surviving `RemoveNotification` DB deletion.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use shell_win32::{
    current_windows_filetime, filetime_to_unix_secs, friendly_app_name_from_primary_id,
};

use super::super::wpn::{WpnEvent, WpnNotification};
use super::dismiss_store::filter_dismissed_notifications;
use super::icons::resolve_notification_icon_on_mta;
use super::types::{
    MAX_NOTIFICATION_ITEMS, NotificationDataSource, SystemNotificationItem,
    SystemNotificationsSnapshot, canonical_group_key, compute_icon_key,
};

#[derive(Debug, Default)]
struct WpnCapturedHistory {
    active: bool,
    items: Vec<SystemNotificationItem>,
    tags: HashMap<u32, (String, String)>,
    owned_after_remove: HashSet<u32>,
}

static WPN_HISTORY: OnceLock<Mutex<WpnCapturedHistory>> = OnceLock::new();

fn wpn_history() -> &'static Mutex<WpnCapturedHistory> {
    WPN_HISTORY.get_or_init(|| Mutex::new(WpnCapturedHistory::default()))
}

/// Pure-Rust conversion from a [`WpnNotification`] to [`SystemNotificationItem`]
/// without performing any COM/disk I/O (safe for unit tests and UI-thread updates).
pub fn wpn_notification_to_system_item(
    notif: &WpnNotification,
    icon_rgba: Option<(u32, u32, Vec<u8>)>,
) -> SystemNotificationItem {
    let app_name = if !notif.app_name.trim().is_empty() {
        notif.app_name.clone()
    } else {
        friendly_app_name_from_primary_id(&notif.aumid)
    };
    let group_key = canonical_group_key(&notif.aumid, &app_name);
    let logo_override_path = notif
        .app_logo
        .clone()
        .or_else(|| notif.icon_uri.clone());
    let icon_key = compute_icon_key(logo_override_path.as_deref(), &group_key);
    let creation_filetime = if notif.arrival_time > 0 {
        notif.arrival_time
    } else if notif.arrival_unix_secs > 0 {
        // Convert Unix seconds to Windows FILETIME (100ns ticks since 1601-01-01) so live WPN /
        // TrayBalloon items never carry `creation_filetime == 0` and get swallowed by a persisted
        // `cleared_before_filetime` watermark.
        notif
            .arrival_unix_secs
            .saturating_add(11_644_473_600)
            .saturating_mul(10_000_000)
    } else {
        current_windows_filetime()
    };
    let timestamp_unix_secs = if notif.arrival_unix_secs > 0 {
        notif.arrival_unix_secs
    } else {
        filetime_to_unix_secs(creation_filetime)
    };
    SystemNotificationItem {
        id: notif.id,
        group_key,
        app_id: notif.aumid.clone(),
        parent_id: notif.parent_id.clone(),
        app_name,
        attribution: notif.attribution.clone(),
        title: notif.title.clone(),
        body: notif.body.clone(),
        launch_arg: notif.launch.clone(),
        activation_type: notif.activation_type.clone(),
        logo_override_path,
        icon_key,
        icon_rgba,
        creation_filetime,
        timestamp_unix_secs,
    }
}

/// Converts a [`WpnNotification`] to [`SystemNotificationItem`] on an MTA background
/// thread, hydrating its `48×48` straight-alpha RGBA icon off the UI thread.
pub fn wpn_notification_to_system_item_on_mta(
    notif: &WpnNotification,
) -> SystemNotificationItem {
    let mut item = wpn_notification_to_system_item(notif, None);
    item.icon_rgba = resolve_notification_icon_on_mta(
        &item.icon_key,
        item.logo_override_path.as_deref(),
        None,
        &item.app_id,
        item.parent_id.as_deref(),
    );
    item
}

/// Pure-Rust event reducer applying [`WpnEvent`] (`Added`, `Updated`, `Deleted(Some)`,
/// `Deleted(None)`) onto a shell-owned notification history list (Design D5).
///
/// - `Added`/`Updated`: deduplicates by `id` OR matching non-empty `(aumid, tag)` in-place,
///   preserving an existing decoded icon when the updated payload lacks one, and keeps the newest
///   notification at index `0` (capped at [`MAX_NOTIFICATION_ITEMS`]).
/// - `Deleted(Some(id))`: removes notification `id` cleanly.
/// - `Deleted(None)` (Windows batch clear `count > 1`): retains notifications already owned by the
///   shell after `RemoveNotification` (`owned_after_remove`) while clearing non-owned native rows.
pub fn apply_wpn_event_to_history(
    items: &mut Vec<SystemNotificationItem>,
    tags: &mut HashMap<u32, (String, String)>,
    owned_after_remove: &mut HashSet<u32>,
    event: &WpnEvent,
    hydrated_item: Option<SystemNotificationItem>,
    removed_from_native: bool,
) -> bool {
    match event {
        WpnEvent::Added(notif) | WpnEvent::Updated(notif) => {
            let mut next = hydrated_item
                .unwrap_or_else(|| wpn_notification_to_system_item(notif, None));
            let clean_tag = notif.tag.trim();
            let existing_idx = items.iter().position(|it| it.id == next.id).or_else(|| {
                if clean_tag.is_empty() {
                    None
                } else {
                    items.iter().position(|it| {
                        tags.get(&it.id).is_some_and(|(a, t)| {
                            a.eq_ignore_ascii_case(&notif.aumid) && t == clean_tag
                        })
                    })
                }
            });

            if let Some(idx) = existing_idx {
                let prev = items.remove(idx);
                if prev.id != next.id {
                    tags.remove(&prev.id);
                    owned_after_remove.remove(&prev.id);
                }
                if next.icon_rgba.is_none() {
                    next.icon_rgba = prev.icon_rgba;
                }
            }
            let id = next.id;
            items.insert(0, next);
            tags.insert(id, (notif.aumid.clone(), clean_tag.to_string()));
            if removed_from_native {
                owned_after_remove.insert(id);
            }
            if items.len() > MAX_NOTIFICATION_ITEMS {
                for evicted in items.drain(MAX_NOTIFICATION_ITEMS..) {
                    tags.remove(&evicted.id);
                    owned_after_remove.remove(&evicted.id);
                }
            }
            true
        }
        WpnEvent::Deleted(Some(id)) => {
            let before = items.len();
            items.retain(|it| it.id != *id);
            tags.remove(id);
            owned_after_remove.remove(id);
            items.len() != before
        }
        WpnEvent::Deleted(None) => {
            let before = items.len();
            items.retain(|it| owned_after_remove.contains(&it.id));
            let live_ids: HashSet<u32> = items.iter().map(|it| it.id).collect();
            tags.retain(|id, _| live_ids.contains(id));
            owned_after_remove.retain(|id| live_ids.contains(id));
            items.len() != before
        }
    }
}

/// Applies a live [`WpnEvent`] to the process-global shell-owned WPN history store
/// (filtering through [`super::NotificationDismissStore`]) and returns the updated snapshot.
pub fn record_wpn_event_in_history(
    event: &WpnEvent,
    hydrated_item: Option<SystemNotificationItem>,
    removed_from_native: bool,
) -> SystemNotificationsSnapshot {
    let mut hist = wpn_history().lock().unwrap_or_else(|e| e.into_inner());
    hist.active = true;
    let WpnCapturedHistory {
        items,
        tags,
        owned_after_remove,
        ..
    } = &mut *hist;
    let _ = apply_wpn_event_to_history(
        items,
        tags,
        owned_after_remove,
        event,
        hydrated_item,
        removed_from_native,
    );
    let mut snapshot_items = hist.items.clone();
    drop(hist);
    filter_dismissed_notifications(&mut snapshot_items);
    SystemNotificationsSnapshot {
        source: NotificationDataSource::WpnTakeover,
        items: snapshot_items,
    }
}

pub(super) fn prune_wpn_history_one(id: u32) {
    let mut hist = wpn_history().lock().unwrap_or_else(|e| e.into_inner());
    hist.items.retain(|it| it.id != id);
    hist.tags.remove(&id);
    hist.owned_after_remove.remove(&id);
}

pub(super) fn prune_wpn_history_group(group_key: &str, ids: &[u32]) {
    let norm = group_key.trim().to_ascii_lowercase();
    let id_set: HashSet<u32> = ids.iter().copied().collect();
    let mut guard = wpn_history().lock().unwrap_or_else(|e| e.into_inner());
    let WpnCapturedHistory {
        items,
        tags,
        owned_after_remove,
        ..
    } = &mut *guard;
    items.retain(|it| {
        let keep = !id_set.contains(&it.id) && !it.group_key.eq_ignore_ascii_case(&norm);
        if !keep {
            tags.remove(&it.id);
            owned_after_remove.remove(&it.id);
        }
        keep
    });
}

pub(super) fn clear_wpn_history() {
    let mut hist = wpn_history().lock().unwrap_or_else(|e| e.into_inner());
    hist.items.clear();
    hist.tags.clear();
    hist.owned_after_remove.clear();
}

pub(super) fn merge_wpn_history_with_snapshot(
    mut base: SystemNotificationsSnapshot,
) -> SystemNotificationsSnapshot {
    let (wpn_active, wpn_items) = {
        let hist = wpn_history().lock().unwrap_or_else(|e| e.into_inner());
        (hist.active, hist.items.clone())
    };
    if !wpn_active && wpn_items.is_empty() {
        return base;
    }
    let mut seen_ids: HashSet<u32> = HashSet::with_capacity(wpn_items.len() + base.items.len());
    let mut merged =
        Vec::with_capacity((wpn_items.len() + base.items.len()).min(MAX_NOTIFICATION_ITEMS));
    for item in wpn_items {
        if seen_ids.insert(item.id) {
            merged.push(item);
        }
    }
    for item in base.items {
        if seen_ids.insert(item.id) {
            merged.push(item);
        }
    }
    filter_dismissed_notifications(&mut merged);
    merged.sort_by(|a, b| {
        b.creation_filetime
            .cmp(&a.creation_filetime)
            .then_with(|| b.id.cmp(&a.id))
    });
    merged.truncate(MAX_NOTIFICATION_ITEMS);
    base.source = NotificationDataSource::WpnTakeover;
    base.items = merged;
    base
}
