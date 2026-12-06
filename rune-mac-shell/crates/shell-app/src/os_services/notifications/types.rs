//! Pure-Rust notification DTOs, constants, and text/group-key helpers.

/// Maximum number of notifications retained in the Notification Center snapshot (large enough to
/// support per-app grouped aggregation like `+19 more notifications`).
pub const MAX_NOTIFICATION_ITEMS: usize = 120;

/// Pixel size of cached notification application/avatar icons (`48×48` crisp at 1x–2.5x DPI).
pub const NOTIFICATION_ICON_PX: u32 = 48;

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

/// Complete notification center snapshot emitted by [`super::super::OsServicesHub`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemNotificationsSnapshot {
    pub source: NotificationDataSource,
    pub items: Vec<SystemNotificationItem>,
}

pub(super) fn canonical_group_key(app_id: &str, app_name: &str) -> String {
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

pub(super) fn compute_icon_key(logo_override_path: Option<&str>, group_key: &str) -> String {
    if let Some(p) = logo_override_path
        && !p.trim().is_empty()
    {
        return format!("logo:{}", p.trim().to_ascii_lowercase());
    }
    format!("app:{group_key}")
}

pub(super) fn split_title_and_body(parts: &[String]) -> (String, String) {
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
