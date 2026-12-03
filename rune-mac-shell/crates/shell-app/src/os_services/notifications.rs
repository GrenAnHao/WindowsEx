//! Dual-engine Windows Toast Notification service (`UserNotificationListener` + Action Center
//! `wpndatabase.db` metadata enrichment & fallback) with:
//! - Explicit idempotent `MtaComGuard::enter()` (`COINIT_MULTITHREADED`) on every worker.
//! - RAII Single-Flight `NOTIFICATIONS_BUSY: AtomicBool` + monotonic `NOTIFICATION_MUTATION_EPOCH`
//!   so stale in-flight refreshes never overwrite a newer clear/dismiss action.
//! - Persistent `NotificationDismissStore` (`%APPDATA%\rune-mac-shell\notifications_dismissed.json`)
//!   applied uniformly to BOTH `WinRtListener` and `ActionCenterDb` so "Clear All", group dismiss,
//!   and single dismiss NEVER bounce back even when Windows delays or restricts `ClearNotifications`.
//! - Multi-tier `48×48` straight-alpha RGBA icon extraction (`appLogoOverride` / `HandlerAssets.IconUri`
//!   -> WinRT `AppDisplayInfo::GetLogo` -> `shell:AppsFolder\<AUMID>` / `.exe` icon fallback).
//! - Native Windows activation flow (protocol URI -> `IApplicationActivationManager::ActivateApplication`
//!   with Toast `launch` args -> executable path launch).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use shell_win32::{
    ActionCenterToastDetail, current_windows_filetime, extract_icon_from_path,
    filetime_to_unix_secs, friendly_app_name_from_primary_id, load_custom_icon_from_path,
    open_settings_uri, query_action_center_toast_details,
};
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};

use super::app_discovery::{
    activate_application_with_args, extract_app_display_logo_straight_rgba_on_mta,
};
use super::thread_pool::{MtaComGuard, submit_mta, submit_mta_single_flight};

/// Maximum number of notifications retained in the Notification Center snapshot (large enough to
/// support per-app grouped aggregation like `+19 more notifications`).
pub const MAX_NOTIFICATION_ITEMS: usize = 120;

/// Pixel size of cached notification application/avatar icons (`48×48` crisp at 1x–2.5x DPI).
pub const NOTIFICATION_ICON_PX: u32 = 48;

/// Maximum number of individual dismissed IDs persisted in `notifications_dismissed.json`.
const MAX_PERSISTED_DISMISSED_IDS: usize = 1024;

/// Single-flight guard preventing overlapping notification sync jobs.
static NOTIFICATIONS_BUSY: AtomicBool = AtomicBool::new(false);

/// Monotonic mutation epoch incremented on every single-dismiss, group-dismiss, or clear-all so
/// an older in-flight refresh can never clobber a newer user dismissal.
static NOTIFICATION_MUTATION_EPOCH: AtomicU64 = AtomicU64::new(1);

/// Active backend supplying [`SystemNotificationsSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotificationDataSource {
    /// Event-driven WPN takeover (`INotificationControllerDataSink` + shell-owned history).
    WpnTakeover,
    /// WinRT `UserNotificationListener` (enriched with `wpndatabase.db` launch/icon metadata).
    WinRtListener,
    /// Read-only `%TEMP%` snapshot of Windows Action Center `wpndatabase.db` (unpackaged fallback).
    ActionCenterDb,
    /// Neither source available on this host.
    #[default]
    Unavailable,
}

/// Pure-Rust structured toast notification summary entry (zero `windows::*` types).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemNotificationItem {
    pub id: u32,
    /// Canonical grouping key (lowercased `app_id` or `app_name`) used for per-app aggregation.
    pub group_key: String,
    /// Original AUMID / `PrimaryId` (e.g. `electron.app.Antigravity`, `QQ`, Edge collection AUMID).
    pub app_id: String,
    /// Optional parent AUMID for web/collection handlers (e.g. `Microsoft.MicrosoftEdge.Stable_...!App`).
    pub parent_id: Option<String>,
    /// Human-readable application or site title (e.g. `Antigravity`, `127.0.0.1`, `Grok Bot`).
    pub app_name: String,
    /// Optional attribution line (e.g. `通过 Microsoft Edge`).
    pub attribution: String,
    pub title: String,
    pub body: String,
    /// Toast XML `<toast launch="...">` or `HandlerAssets.LaunchArgs` activation argument.
    pub launch_arg: String,
    /// Toast XML `<toast activationType="...">` (`foreground`, `protocol`, `background`).
    pub activation_type: String,
    /// Optional resolved local image path from `appLogoOverride` or `HandlerAssets.IconUri`.
    pub logo_override_path: Option<String>,
    /// Cache key identifying the resolved icon texture (`logo:<path>` or `app:<group_key>`).
    pub icon_key: String,
    /// Optional decoded straight-alpha RGBA8 icon `(width, height, pixels)`.
    pub icon_rgba: Option<(u32, u32, Vec<u8>)>,
    /// Original Windows 100ns `FILETIME` timestamp for exact dismiss watermarking.
    pub creation_filetime: i64,
    pub timestamp_unix_secs: i64,
}

/// Complete notification center snapshot emitted by [`super::OsServicesHub`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemNotificationsSnapshot {
    pub source: NotificationDataSource,
    pub items: Vec<SystemNotificationItem>,
}

// ---------------------------------------------------------------------------
// Persistent NotificationDismissStore (Prevents Bounce-Back Across Refreshes & Restarts)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct NotificationDismissStore {
    path: Option<PathBuf>,
    cleared_before_filetime: i64,
    dismissed_ids: HashSet<u32>,
    dismissed_groups_before: HashMap<String, i64>,
}

fn default_dismiss_store_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("rune-mac-shell")
            .join("notifications_dismissed.json"),
    )
}

fn escape_json_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn unescape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Ok(cp) = u32::from_str_radix(&hex, 16)
                        && let Some(c) = char::from_u32(cp)
                    {
                        out.push(c);
                    }
                }
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(ch);
        }
    }
    out
}

impl NotificationDismissStore {
    pub fn in_memory() -> Self {
        Self::default()
    }

    pub fn load_or_init_at(path: PathBuf) -> Self {
        let mut store = Self {
            path: Some(path.clone()),
            ..Self::default()
        };
        if let Ok(raw) = std::fs::read_to_string(&path) {
            store.decode_json(&raw);
        }
        store
    }

    fn load_default() -> Self {
        match default_dismiss_store_path() {
            Some(p) => Self::load_or_init_at(p),
            None => Self::in_memory(),
        }
    }

    fn encode_json(&self) -> String {
        let mut out = String::with_capacity(512);
        out.push_str("{\n");
        out.push_str(&format!(
            "  \"cleared_before_filetime\": {},\n",
            self.cleared_before_filetime
        ));
        let mut ids: Vec<u32> = self.dismissed_ids.iter().copied().collect();
        ids.sort_unstable();
        if ids.len() > MAX_PERSISTED_DISMISSED_IDS {
            let drain = ids.len() - MAX_PERSISTED_DISMISSED_IDS;
            ids.drain(..drain);
        }
        out.push_str("  \"dismissed_ids\": [");
        for (i, id) in ids.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(&id.to_string());
        }
        out.push_str("],\n");
        out.push_str("  \"dismissed_groups_before\": {\n");
        let mut keys: Vec<&String> = self.dismissed_groups_before.keys().collect();
        keys.sort();
        for (i, k) in keys.iter().enumerate() {
            out.push_str("    ");
            escape_json_str(k, &mut out);
            let ts = self.dismissed_groups_before.get(*k).copied().unwrap_or(0);
            out.push_str(&format!(": {ts}"));
            if i + 1 < keys.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  }\n}\n");
        out
    }

    fn decode_json(&mut self, raw: &str) {
        let s = raw.trim().trim_start_matches('\u{feff}');
        if let Some(pos) = s.find("\"cleared_before_filetime\"")
            && let Some(colon) = s[pos..].find(':')
        {
            let rest = s[pos + colon + 1..].trim_start();
            let num: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            if let Ok(v) = num.parse::<i64>() {
                self.cleared_before_filetime = v;
            }
        }
        if let Some(pos) = s.find("\"dismissed_ids\"")
            && let Some(lb) = s[pos..].find('[')
            && let Some(rb) = s[pos + lb + 1..].find(']')
        {
            let inner = &s[pos + lb + 1..pos + lb + 1 + rb];
            for tok in inner.split(',') {
                if let Ok(id) = tok.trim().parse::<u32>() {
                    self.dismissed_ids.insert(id);
                }
            }
        }
        if let Some(pos) = s.find("\"dismissed_groups_before\"")
            && let Some(lb) = s[pos..].find('{')
            && let Some(rb) = s[pos + lb + 1..].find('}')
        {
            let inner = &s[pos + lb + 1..pos + lb + 1 + rb];
            for line in inner.lines() {
                let t = line.trim().trim_end_matches(',');
                if t.is_empty() {
                    continue;
                }
                if let Some(stripped) = t.strip_prefix('"')
                    && let Some((raw_k, raw_v)) = stripped.rsplit_once("\":")
                {
                    let key = unescape_json_str(raw_k);
                    if let Ok(ts) = raw_v.trim().parse::<i64>()
                        && !key.is_empty()
                    {
                        self.dismissed_groups_before.insert(key, ts);
                    }
                }
            }
        }
    }

    fn save(&self) {
        let Some(ref path) = self.path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let encoded = self.encode_json();
        let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
        if std::fs::write(&tmp, encoded.as_bytes()).is_ok() {
            let _ = std::fs::rename(&tmp, path).or_else(|_| {
                let res = std::fs::copy(&tmp, path).map(|_| ());
                let _ = std::fs::remove_file(&tmp);
                res
            });
        }
    }

    pub fn is_dismissed(&self, id: u32, group_key: &str, creation_filetime: i64) -> bool {
        if self.dismissed_ids.contains(&id) {
            return true;
        }
        if self.cleared_before_filetime > 0
            && (creation_filetime <= 0 || creation_filetime <= self.cleared_before_filetime)
        {
            return true;
        }
        if let Some(&group_ts) = self.dismissed_groups_before.get(group_key)
            && group_ts > 0
            && (creation_filetime <= 0 || creation_filetime <= group_ts)
        {
            return true;
        }
        false
    }

    pub fn dismiss_one(&mut self, id: u32) {
        self.dismissed_ids.insert(id);
        self.trim_ids();
        self.save();
    }

    pub fn dismiss_group(&mut self, group_key: &str, ids: &[u32], max_filetime: i64) {
        let watermark = current_windows_filetime().max(max_filetime);
        let entry = self
            .dismissed_groups_before
            .entry(group_key.to_string())
            .or_insert(0);
        *entry = (*entry).max(watermark);
        for &id in ids {
            self.dismissed_ids.insert(id);
        }
        self.trim_ids();
        self.save();
    }

    pub fn clear_all(&mut self, current_ids: &[u32], max_filetime: i64) {
        let watermark = current_windows_filetime().max(max_filetime);
        self.cleared_before_filetime = self.cleared_before_filetime.max(watermark);
        for &id in current_ids {
            self.dismissed_ids.insert(id);
        }
        self.trim_ids();
        self.save();
    }

    fn trim_ids(&mut self) {
        if self.dismissed_ids.len() > MAX_PERSISTED_DISMISSED_IDS {
            let mut sorted: Vec<u32> = self.dismissed_ids.iter().copied().collect();
            sorted.sort_unstable();
            let keep_from = sorted.len() - MAX_PERSISTED_DISMISSED_IDS;
            self.dismissed_ids = sorted[keep_from..].iter().copied().collect();
        }
    }
}

static DISMISS_STORE: OnceLock<Mutex<NotificationDismissStore>> = OnceLock::new();

fn dismiss_store() -> &'static Mutex<NotificationDismissStore> {
    DISMISS_STORE.get_or_init(|| Mutex::new(NotificationDismissStore::load_default()))
}

// ---------------------------------------------------------------------------
// Shell-Owned In-Memory WPN History (Survives `RemoveNotification` DB Deletion)
// ---------------------------------------------------------------------------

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

/// Pure-Rust conversion from a [`super::wpn::WpnNotification`] to [`SystemNotificationItem`]
/// without performing any COM/disk I/O (safe for unit tests and UI-thread updates).
pub fn wpn_notification_to_system_item(
    notif: &super::wpn::WpnNotification,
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

/// Converts a [`super::wpn::WpnNotification`] to [`SystemNotificationItem`] on an MTA background
/// thread, hydrating its `48×48` straight-alpha RGBA icon off the UI thread.
pub fn wpn_notification_to_system_item_on_mta(
    notif: &super::wpn::WpnNotification,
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

/// Pure-Rust event reducer applying [`super::wpn::WpnEvent`] (`Added`, `Updated`, `Deleted(Some)`,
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
    event: &super::wpn::WpnEvent,
    hydrated_item: Option<SystemNotificationItem>,
    removed_from_native: bool,
) -> bool {
    match event {
        super::wpn::WpnEvent::Added(notif) | super::wpn::WpnEvent::Updated(notif) => {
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
        super::wpn::WpnEvent::Deleted(Some(id)) => {
            let before = items.len();
            items.retain(|it| it.id != *id);
            tags.remove(id);
            owned_after_remove.remove(id);
            items.len() != before
        }
        super::wpn::WpnEvent::Deleted(None) => {
            let before = items.len();
            items.retain(|it| owned_after_remove.contains(&it.id));
            let live_ids: HashSet<u32> = items.iter().map(|it| it.id).collect();
            tags.retain(|id, _| live_ids.contains(id));
            owned_after_remove.retain(|id| live_ids.contains(id));
            items.len() != before
        }
    }
}

/// Applies a live [`super::wpn::WpnEvent`] to the process-global shell-owned WPN history store
/// (filtering through [`NotificationDismissStore`]) and returns the updated snapshot.
pub fn record_wpn_event_in_history(
    event: &super::wpn::WpnEvent,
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

fn prune_wpn_history_one(id: u32) {
    let mut hist = wpn_history().lock().unwrap_or_else(|e| e.into_inner());
    hist.items.retain(|it| it.id != id);
    hist.tags.remove(&id);
    hist.owned_after_remove.remove(&id);
}

fn prune_wpn_history_group(group_key: &str, ids: &[u32]) {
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

fn clear_wpn_history() {
    let mut hist = wpn_history().lock().unwrap_or_else(|e| e.into_inner());
    hist.items.clear();
    hist.tags.clear();
    hist.owned_after_remove.clear();
}

fn merge_wpn_history_with_snapshot(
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
    let mut merged = Vec::with_capacity((wpn_items.len() + base.items.len()).min(MAX_NOTIFICATION_ITEMS));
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

// ---------------------------------------------------------------------------
// Multi-Tier Straight-Alpha Icon Cache (`48×48` RGBA, Zero Duplicate Decoding)
// ---------------------------------------------------------------------------

type CachedNotificationIcon = Option<(u32, u32, Vec<u8>)>;
type NotificationIconCacheMap = HashMap<String, CachedNotificationIcon>;

static ICON_CACHE: OnceLock<Mutex<NotificationIconCacheMap>> = OnceLock::new();

fn icon_cache() -> &'static Mutex<NotificationIconCacheMap> {
    ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_lookup_icon(key: &str) -> Option<Option<(u32, u32, Vec<u8>)>> {
    icon_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .cloned()
}

fn cache_store_icon(key: String, val: Option<(u32, u32, Vec<u8>)>) {
    let mut map = icon_cache().lock().unwrap_or_else(|e| e.into_inner());
    if map.len() >= 128 && !map.contains_key(&key) {
        map.clear();
    }
    map.insert(key, val);
}

fn load_image_file_straight_rgba(path: &str) -> Option<(u32, u32, Vec<u8>)> {
    let p = Path::new(path);
    if !p.is_file() {
        return None;
    }
    let icon = load_custom_icon_from_path(p, NOTIFICATION_ICON_PX)
        .or_else(|_| extract_icon_from_path(p, NOTIFICATION_ICON_PX))
        .ok()?;
    let straight = icon.to_straight_rgba();
    Some((icon.width, icon.height, straight))
}

fn extract_shell_aumid_icon_straight_rgba(aumid: &str) -> Option<(u32, u32, Vec<u8>)> {
    let clean = aumid.trim();
    if clean.is_empty() {
        return None;
    }
    // 1. Direct filesystem `.exe` path (if primary_id is a path)
    if (clean.contains('\\') || clean.contains('/'))
        && Path::new(clean).is_file()
        && let Ok(icon) = extract_icon_from_path(Path::new(clean), NOTIFICATION_ICON_PX)
    {
        let straight = icon.to_straight_rgba();
        return Some((icon.width, icon.height, straight));
    }
    // 2. Shell `shell:AppsFolder\<AUMID>` extraction (works for UWP, MSIX, and Electron/Win32 AUMIDs)
    let virtual_path = PathBuf::from(format!(r"shell:AppsFolder\{clean}"));
    if let Ok(icon) = extract_icon_from_path(&virtual_path, NOTIFICATION_ICON_PX) {
        let straight = icon.to_straight_rgba();
        return Some((icon.width, icon.height, straight));
    }
    None
}

fn resolve_notification_icon_on_mta(
    icon_key: &str,
    logo_override_path: Option<&str>,
    winrt_display_info: Option<&windows::ApplicationModel::AppDisplayInfo>,
    app_id: &str,
    parent_id: Option<&str>,
) -> Option<(u32, u32, Vec<u8>)> {
    if let Some(cached) = cache_lookup_icon(icon_key) {
        return cached;
    }

    let resolved = logo_override_path
        .and_then(load_image_file_straight_rgba)
        .or_else(|| {
            winrt_display_info
                .and_then(|d| extract_app_display_logo_straight_rgba_on_mta(d, NOTIFICATION_ICON_PX))
        })
        .or_else(|| extract_shell_aumid_icon_straight_rgba(app_id))
        .or_else(|| parent_id.and_then(extract_shell_aumid_icon_straight_rgba));

    // Only cache positive hits (or negative hits after full probe) so newly unpacked icons can appear.
    cache_store_icon(icon_key.to_string(), resolved.clone());
    resolved
}

// ---------------------------------------------------------------------------
// Normalization & Parsing
// ---------------------------------------------------------------------------

fn canonical_group_key(app_id: &str, app_name: &str) -> String {
    let a = app_id.trim();
    if !a.is_empty() {
        return a.to_ascii_lowercase();
    }
    let n = app_name.trim();
    if !n.is_empty() {
        return n.to_ascii_lowercase();
    }
    "windows".to_string()
}

fn compute_icon_key(logo_override_path: Option<&str>, group_key: &str) -> String {
    if let Some(p) = logo_override_path
        && !p.trim().is_empty()
    {
        return format!("logo:{}", p.trim().to_ascii_lowercase());
    }
    format!("app:{group_key}")
}

fn split_title_and_body(parts: &[String]) -> (String, String) {
    let cleaned: Vec<String> = parts
        .iter()
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
        .collect();
    match cleaned.len() {
        0 => (String::new(), String::new()),
        1 => (cleaned[0].clone(), String::new()),
        _ => (cleaned[0].clone(), cleaned[1..].join(" · ")),
    }
}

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

fn filter_with_dismiss_store(items: Vec<SystemNotificationItem>) -> Vec<SystemNotificationItem> {
    let store = dismiss_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    items
        .into_iter()
        .filter(|it| !store.is_dismissed(it.id, &it.group_key, it.creation_filetime))
        .collect()
}

/// Reads the best available notification snapshot on MTA: WinRT `UserNotificationListener` first,
/// falling back seamlessly to Windows Action Center `wpndatabase.db`, and ALWAYS applying the
/// persistent [`NotificationDismissStore`] filter across BOTH engines so cleared items never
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

/// Filters `items` in-place against the persistent [`NotificationDismissStore`] (fast in-memory
/// check, zero disk I/O) so even an event queued before a Clear-All / Dismiss mutation can never
/// bounce dismissed notifications back into `ShellRuntime`.
pub fn filter_dismissed_notifications(items: &mut Vec<SystemNotificationItem>) {
    let store = dismiss_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    items.retain(|n| !store.is_dismissed(n.id, &n.group_key, n.creation_filetime));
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
/// [`NotificationDismissStore`] immediately, attempting WinRT `RemoveNotification`, and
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
///    [`NotificationDismissStore`] immediately so neither `WinRtListener` nor `ActionCenterDb`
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

// ---------------------------------------------------------------------------
// System-Native Notification Activation (Protocol -> AUMID -> Path Fallback)
// ---------------------------------------------------------------------------

/// Returns `true` when `s` looks like a shell-launchable URI scheme (e.g., `https://...`,
/// `ntqq-notification://...`, `ms-settings:...`, `tg://...`).
pub fn looks_like_activation_uri(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.starts_with('{') {
        return false;
    }
    if let Some((scheme, rest)) = trimmed.split_once(':') {
        // Reject Windows drive letters like `C:\...`
        if scheme.len() <= 1 {
            return false;
        }
        let scheme_ok = scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
        scheme_ok && !rest.is_empty() && (rest.starts_with("//") || scheme.eq_ignore_ascii_case("ms-settings") || scheme.eq_ignore_ascii_case("mailto"))
    } else {
        false
    }
}

/// Routes a Toast activation payload (`launch_arg` / protocol URI) to an already-running packaged
/// UWP/MSIX application (such as Microsoft Edge web notifications) on an MTA worker thread.
///
/// **Never** cold-launches unpackaged desktop `.exe` paths: callers must first verify the target
/// application is already running so clicking a retained notification from an exited app never
/// spawns a brand-new process.
pub fn activate_system_notification_on_mta(item: &SystemNotificationItem) -> bool {
    let _com = MtaComGuard::enter();
    let launch = item.launch_arg.trim();
    let is_protocol = item.activation_type.eq_ignore_ascii_case("protocol")
        || looks_like_activation_uri(launch);

    if is_protocol && !launch.is_empty() && open_settings_uri(launch).is_ok() {
        return true;
    }

    let args_opt = (!launch.is_empty()).then_some(launch);
    if item.app_id.contains('!')
        && activate_application_with_args(item.app_id.trim(), args_opt).is_ok()
    {
        return true;
    }
    if let Some(ref parent) = item.parent_id
        && parent.contains('!')
        && activate_application_with_args(parent.trim(), args_opt).is_ok()
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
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
}
