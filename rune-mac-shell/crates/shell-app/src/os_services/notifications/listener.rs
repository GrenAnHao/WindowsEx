//! WinRT `UserNotificationListener` + `wpndatabase.db` reader, single-flight async refresh,
//! and epoch-guarded dismissal/clear operations.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use shell_win32::{
    ActionCenterToastDetail, filetime_to_unix_secs, friendly_app_name_from_primary_id,
    query_action_center_toast_details,
};
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};

use super::super::thread_pool::{MtaComGuard, submit_mta, submit_mta_single_flight};
use super::dismiss_store::{dismiss_store, filter_with_dismiss_store};
use super::icons::resolve_notification_icon_on_mta;
use super::types::{
    MAX_NOTIFICATION_ITEMS, NotificationDataSource, SystemNotificationItem,
    SystemNotificationsSnapshot, canonical_group_key, compute_icon_key, split_title_and_body,
};
use super::wpn_history::{
    clear_wpn_history, merge_wpn_history_with_snapshot, prune_wpn_history_group,
    prune_wpn_history_one,
};

/// Single-flight guard preventing overlapping notification sync jobs.
static NOTIFICATIONS_BUSY: AtomicBool = AtomicBool::new(false);

/// Monotonic mutation epoch incremented on every single-dismiss, group-dismiss, or clear-all so
/// an older in-flight refresh can never clobber a newer user dismissal.
static NOTIFICATION_MUTATION_EPOCH: AtomicU64 = AtomicU64::new(1);

fn parse_user_notification(
    notif: &UserNotification,
    db_enrichment: &HashMap<u32, ActionCenterToastDetail>,
) -> Option<SystemNotificationItem> {
    let id = notif.Id().ok()?;
    let creation_filetime = notif
        .CreationTime()
        .map(|dt| dt.UniversalTime)
        .unwrap_or(0);
    let binding_name = KnownNotificationBindings::ToastGeneric().ok()?;
    let texts = notif
        .Notification()
        .ok()?
        .Visual()
        .ok()?
        .GetBinding(&binding_name)
        .ok()?
        .GetTextElements()
        .ok()?;

    let mut parts = Vec::new();
    let count = texts.Size().unwrap_or(0);
    for idx in 0..count {
        if let Ok(el) = texts.GetAt(idx)
            && let Ok(t) = el.Text()
        {
            parts.push(t.to_string());
        }
    }

    let app_info = notif.AppInfo().ok();
    let display_info = app_info.as_ref().and_then(|a| a.DisplayInfo().ok());
    let winrt_aumid = app_info
        .as_ref()
        .and_then(|a| a.AppUserModelId().ok())
        .map(|s| s.to_string().trim().to_string())
        .unwrap_or_default();
    let winrt_app_name = display_info
        .as_ref()
        .and_then(|d| d.DisplayName().ok())
        .map(|s| s.to_string().trim().to_string())
        .unwrap_or_default();

    let db_meta = db_enrichment.get(&id);
    let app_id = if !winrt_aumid.is_empty() {
        winrt_aumid
    } else {
        db_meta.map(|m| m.app_id.clone()).unwrap_or_default()
    };
    let parent_id = db_meta.and_then(|m| m.parent_id.clone());
    let app_name = if !winrt_app_name.is_empty() {
        winrt_app_name
    } else if let Some(m) = db_meta
        && !m.app_name.is_empty()
    {
        m.app_name.clone()
    } else {
        friendly_app_name_from_primary_id(&app_id)
    };

    let (mut title, mut body) = split_title_and_body(&parts);
    let mut attribution = String::new();
    let mut launch_arg = String::new();
    let mut activation_type = String::new();
    let mut logo_override_path = None;
    if let Some(m) = db_meta {
        if !m.title.is_empty() {
            title = m.title.clone();
            body = m.body.clone();
        }
        attribution = m.attribution.clone();
        launch_arg = m.launch_arg.clone();
        activation_type = m.activation_type.clone();
        logo_override_path = m.logo_override_path.clone();
    }

    let group_key = canonical_group_key(&app_id, &app_name);
    let icon_key = compute_icon_key(logo_override_path.as_deref(), &group_key);
    let icon_rgba = resolve_notification_icon_on_mta(
        &icon_key,
        logo_override_path.as_deref(),
        display_info.as_ref(),
        &app_id,
        parent_id.as_deref(),
    );

    Some(SystemNotificationItem {
        id,
        group_key,
        app_id,
        parent_id,
        app_name,
        attribution,
        title,
        body,
        launch_arg,
        activation_type,
        logo_override_path,
        icon_key,
        icon_rgba,
        creation_filetime,
        timestamp_unix_secs: filetime_to_unix_secs(creation_filetime),
    })
}

/// Attempts to read live Windows toast notifications via WinRT `UserNotificationListener` on MTA,
/// enriched with `wpndatabase.db` launch/attribution/logo metadata.
///
/// Returns `None` gracefully when the app is unpackaged or access is not `Allowed`.
pub fn read_system_notifications_on_mta() -> Option<Vec<SystemNotificationItem>> {
    let _com = MtaComGuard::enter();
    let listener = UserNotificationListener::Current().ok()?;
    if listener.GetAccessStatus().ok()? != UserNotificationListenerAccessStatus::Allowed {
        return None;
    }
    let collection = listener
        .GetNotificationsAsync(NotificationKinds::Toast)
        .ok()?
        .join()
        .ok()?;
    let count = collection.Size().unwrap_or(0);

    // Enrich with `wpndatabase.db` metadata (`launch`, `activationType`, `attribution`, `IconUri`).
    let db_enrichment: HashMap<u32, ActionCenterToastDetail> =
        query_action_center_toast_details(200)
            .into_iter()
            .map(|rec| (rec.id, rec))
            .collect();

    let mut items = Vec::with_capacity((count as usize).min(MAX_NOTIFICATION_ITEMS));
    for idx in 0..count {
        if let Ok(notif) = collection.GetAt(idx)
            && let Some(parsed) = parse_user_notification(&notif, &db_enrichment)
        {
            items.push(parsed);
        }
    }
    // Sort newest first deterministically.
    items.sort_by(|a, b| {
        b.creation_filetime
            .cmp(&a.creation_filetime)
            .then_with(|| b.id.cmp(&a.id))
    });
    items.truncate(MAX_NOTIFICATION_ITEMS);
    Some(items)
}

/// Reads the best available notification snapshot on MTA: WinRT `UserNotificationListener` first,
/// falling back seamlessly to Windows Action Center `wpndatabase.db`, and ALWAYS applying the
/// persistent [`super::NotificationDismissStore`] filter across BOTH engines so cleared items never
/// bounce back.
pub fn read_system_notifications_snapshot_on_mta() -> SystemNotificationsSnapshot {
    if let Some(raw_items) = read_system_notifications_on_mta() {
        return merge_wpn_history_with_snapshot(SystemNotificationsSnapshot {
            source: NotificationDataSource::WinRtListener,
            items: filter_with_dismiss_store(raw_items),
        });
    }

    let db_items = query_action_center_toast_details(MAX_NOTIFICATION_ITEMS * 2);
    let store = dismiss_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    let mut items = Vec::with_capacity(db_items.len().min(MAX_NOTIFICATION_ITEMS));
    for rec in db_items {
        let group_key = canonical_group_key(&rec.app_id, &rec.app_name);
        if store.is_dismissed(rec.id, &group_key, rec.arrival_time) {
            continue;
        }
        let icon_key = compute_icon_key(rec.logo_override_path.as_deref(), &group_key);
        let icon_rgba = resolve_notification_icon_on_mta(
            &icon_key,
            rec.logo_override_path.as_deref(),
            None,
            &rec.app_id,
            rec.parent_id.as_deref(),
        );
        items.push(SystemNotificationItem {
            id: rec.id,
            group_key,
            app_id: rec.app_id,
            parent_id: rec.parent_id,
            app_name: rec.app_name,
            attribution: rec.attribution,
            title: rec.title,
            body: rec.body,
            launch_arg: rec.launch_arg,
            activation_type: rec.activation_type,
            logo_override_path: rec.logo_override_path,
            icon_key,
            icon_rgba,
            creation_filetime: rec.arrival_time,
            timestamp_unix_secs: rec.arrival_unix_secs,
        });
        if items.len() >= MAX_NOTIFICATION_ITEMS {
            break;
        }
    }

    merge_wpn_history_with_snapshot(SystemNotificationsSnapshot {
        source: NotificationDataSource::ActionCenterDb,
        items,
    })
}

/// Returns the current monotonic notification mutation epoch.
#[inline]
pub fn current_notification_mutation_epoch() -> u64 {
    NOTIFICATION_MUTATION_EPOCH.load(Ordering::Acquire)
}

/// Triggers a single-flight asynchronous notification sync on the MTA thread pool.
///
/// Drops the result silently if a newer dismiss/clear mutation occurred while reading so stale
/// snapshots can never bounce cleared items back into the UI.
pub fn refresh_system_notifications_async(
    on_done: impl FnOnce(SystemNotificationsSnapshot) + Send + 'static,
) -> bool {
    let start_epoch = NOTIFICATION_MUTATION_EPOCH.load(Ordering::Acquire);
    submit_mta_single_flight(&NOTIFICATIONS_BUSY, move || {
        let snap = read_system_notifications_snapshot_on_mta();
        if NOTIFICATION_MUTATION_EPOCH.load(Ordering::Acquire) == start_epoch {
            on_done(snap);
        }
    })
}

/// Dismisses one toast notification by `id` asynchronously on MTA (updating persistent
/// [`super::NotificationDismissStore`] immediately, attempting WinRT `RemoveNotification`, and
/// reconciling without ever bouncing the dismissed item back).
pub fn dismiss_system_notification_async(
    id: u32,
    on_done: impl FnOnce(SystemNotificationsSnapshot) + Send + 'static,
) {
    let epoch = NOTIFICATION_MUTATION_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    // Update the persistent dismiss store synchronously before returning so any concurrent refresh
    // immediately respects this dismissal.
    dismiss_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .dismiss_one(id);
    prune_wpn_history_one(id);

    submit_mta(move || {
        let _com = MtaComGuard::enter();
        if let Ok(listener) = UserNotificationListener::Current()
            && listener.GetAccessStatus().ok()
                == Some(UserNotificationListenerAccessStatus::Allowed)
        {
            let _ = listener.RemoveNotification(id);
        }
        let snap = read_system_notifications_snapshot_on_mta();
        if NOTIFICATION_MUTATION_EPOCH.load(Ordering::Acquire) == epoch {
            on_done(snap);
        }
    });
}

/// Dismisses all notifications belonging to one application `group_key` asynchronously on MTA.
pub fn dismiss_system_notification_group_async(
    group_key: String,
    ids: Vec<u32>,
    max_filetime: i64,
    on_done: impl FnOnce(SystemNotificationsSnapshot) + Send + 'static,
) {
    let epoch = NOTIFICATION_MUTATION_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    dismiss_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .dismiss_group(&group_key, &ids, max_filetime);
    prune_wpn_history_group(&group_key, &ids);

    submit_mta(move || {
        let _com = MtaComGuard::enter();
        if let Ok(listener) = UserNotificationListener::Current()
            && listener.GetAccessStatus().ok()
                == Some(UserNotificationListenerAccessStatus::Allowed)
        {
            for id in ids {
                let _ = listener.RemoveNotification(id);
            }
        }
        let snap = read_system_notifications_snapshot_on_mta();
        if NOTIFICATION_MUTATION_EPOCH.load(Ordering::Acquire) == epoch {
            on_done(snap);
        }
    });
}

/// Clears all currently visible notifications asynchronously on MTA:
/// 1. Bumps `NOTIFICATION_MUTATION_EPOCH` so any in-flight refresh is dropped.
/// 2. Persists `cleared_before_filetime = max(now, max_filetime)` and all `current_ids` into
///    [`super::NotificationDismissStore`] immediately so neither `WinRtListener` nor `ActionCenterDb`
///    can ever bounce cleared items back.
/// 3. Removes each notification via `RemoveNotification(id)` AND calls `ClearNotifications()` on
///    Windows `UserNotificationListener` when authorized.
pub fn clear_all_system_notifications_async(
    current_ids: Vec<u32>,
    max_filetime: i64,
    on_done: impl FnOnce(SystemNotificationsSnapshot) + Send + 'static,
) {
    let epoch = NOTIFICATION_MUTATION_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    dismiss_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear_all(&current_ids, max_filetime);
    clear_wpn_history();

    submit_mta(move || {
        let _com = MtaComGuard::enter();
        if let Ok(listener) = UserNotificationListener::Current()
            && listener.GetAccessStatus().ok()
                == Some(UserNotificationListenerAccessStatus::Allowed)
        {
            // Remove individually first (often succeeds even when bulk ClearNotifications is
            // throttled/delayed for unpackaged callers), then invoke bulk ClearNotifications.
            for id in &current_ids {
                let _ = listener.RemoveNotification(*id);
            }
            let _ = listener.ClearNotifications();
        }
        let snap = read_system_notifications_snapshot_on_mta();
        if NOTIFICATION_MUTATION_EPOCH.load(Ordering::Acquire) == epoch {
            on_done(snap);
        }
    });
}
