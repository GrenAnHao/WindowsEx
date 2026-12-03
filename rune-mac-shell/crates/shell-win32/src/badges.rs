//! Dock Unread Red Badges (`(N)` / `(99+)` title count + Windows Action Center toasts).
//!
//! All `wpndatabase.db` SQLite access has been consolidated into
//! `crates/shell-app/src/os_services/wpn/wpndb.rs` (single-source reader). This module retains
//! pure unread badge counting, per-app "last seen" FILETIME watermarks in
//! `%APPDATA%\rune-mac-shell\badge_seen.json`, Toast XML / URI utilities, and a read-only reader
//! hook that `shell-app` registers at startup so legacy callers (`query_action_center_toasts*` and
//! `resource_soak.rs`) continue to work with zero SQLite duplication.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::Result;
use crate::dock_store::{atomic_write_json_file, json_escape_str};

const FILETIME_UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;

/// Callback signature for delegating Action Center toast summary queries to `shell-app`'s single
/// `wpndatabase.db` reader (`os_services::wpn::wpndb`).
pub type ActionCenterToastReader = fn() -> Vec<ActionCenterToast>;

/// Callback signature for delegating rich Action Center toast queries to `shell-app`'s single
/// `wpndatabase.db` reader (`os_services::wpn::wpndb`).
pub type ActionCenterToastDetailReader = fn(usize) -> Vec<ActionCenterToastDetail>;

static ACTION_CENTER_TOAST_READER: OnceLock<RwLock<Option<ActionCenterToastReader>>> =
    OnceLock::new();
static ACTION_CENTER_TOAST_DETAIL_READER: OnceLock<RwLock<Option<ActionCenterToastDetailReader>>> =
    OnceLock::new();

fn toast_reader_slot() -> &'static RwLock<Option<ActionCenterToastReader>> {
    ACTION_CENTER_TOAST_READER.get_or_init(|| RwLock::new(None))
}

fn toast_detail_reader_slot() -> &'static RwLock<Option<ActionCenterToastDetailReader>> {
    ACTION_CENTER_TOAST_DETAIL_READER.get_or_init(|| RwLock::new(None))
}

/// Registers (or clears with `None`) the read-only callback backing [`query_action_center_toasts`].
pub fn register_action_center_toast_reader(reader: Option<ActionCenterToastReader>) {
    let mut guard = toast_reader_slot()
        .write()
        .unwrap_or_else(|e| e.into_inner());
    *guard = reader;
}

/// Registers (or clears with `None`) the read-only callback backing
/// [`query_action_center_toast_details`].
pub fn register_action_center_toast_detail_reader(reader: Option<ActionCenterToastDetailReader>) {
    let mut guard = toast_detail_reader_slot()
        .write()
        .unwrap_or_else(|e| e.into_inner());
    *guard = reader;
}

/// A pending Action Center toast record queried from `wpndatabase.db`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionCenterToast {
    pub app_id: String,
    pub arrival_time: i64,
}

/// Parsed fields extracted from a Windows Toast XML `<toast>` payload.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ToastXmlMetadata {
    pub title: String,
    pub body: String,
    pub attribution: String,
    pub launch_arg: String,
    pub activation_type: String,
    pub logo_override_path: Option<String>,
}

/// Rich Action Center toast record parsed from `wpndatabase.db` (`Notification` +
/// `NotificationHandler` + `HandlerAssets` + `Payload` XML).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionCenterToastDetail {
    pub id: u32,
    pub app_id: String,
    pub parent_id: Option<String>,
    pub app_name: String,
    pub attribution: String,
    pub title: String,
    pub body: String,
    pub launch_arg: String,
    pub activation_type: String,
    pub logo_override_path: Option<String>,
    pub arrival_time: i64,
    pub arrival_unix_secs: i64,
}

/// Returns the current UTC timestamp in 100-nanosecond Windows `FILETIME` ticks.
#[inline]
pub fn current_windows_filetime() -> i64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    ((nanos / 100) as i64).saturating_add(FILETIME_UNIX_EPOCH_TICKS)
}

/// Converts a 100-nanosecond Windows `FILETIME` timestamp to Unix epoch seconds (`0` if pre-1970).
#[inline]
pub fn filetime_to_unix_secs(filetime: i64) -> i64 {
    if filetime <= FILETIME_UNIX_EPOCH_TICKS {
        0
    } else {
        (filetime - FILETIME_UNIX_EPOCH_TICKS) / 10_000_000
    }
}

fn parse_enclosed_count(segment: &str, close: char) -> Option<u32> {
    let digits: String = segment
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() || digits.len() > 4 {
        return None;
    }
    let rest = &segment[digits.len()..];
    let rest = rest.strip_prefix('+').unwrap_or(rest);
    if !rest.starts_with(close) {
        return None;
    }
    let val: u32 = digits.parse().ok()?;
    if val == 0 || (1900..=2099).contains(&val) {
        return None;
    }
    Some(val.min(999))
}

/// Extracts an unread notification badge count from a window title (`(3) Slack`, `微信 (12)`,
/// `WhatsApp (99+)`, `[4] Mail`). Ignores year-like 4-digit numbers (`1900..=2099`) and zero.
pub fn parse_unread_count_from_title(title: &str) -> u32 {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if let Some(after_open) = trimmed.strip_prefix('(')
        && let Some(n) = parse_enclosed_count(after_open, ')')
    {
        return n;
    }
    if let Some(after_open) = trimmed.strip_prefix('[')
        && let Some(n) = parse_enclosed_count(after_open, ']')
    {
        return n;
    }
    if let Some((before_close, _)) = trimmed.rsplit_once(')')
        && let Some((_, inner)) = before_close.rsplit_once('(')
    {
        let reconstituted = format!("{inner})");
        if let Some(n) = parse_enclosed_count(&reconstituted, ')') {
            return n;
        }
    }
    if let Some((before_close, _)) = trimmed.rsplit_once(']')
        && let Some((_, inner)) = before_close.rsplit_once('[')
    {
        let reconstituted = format!("{inner}]");
        if let Some(n) = parse_enclosed_count(&reconstituted, ']') {
            return n;
        }
    }
    0
}

/// Queries live toast records (`PrimaryId`, `ArrivalTime`) via the read-only reader registered by
/// `shell-app::os_services::wpn::wpndb`. Returns an empty `Vec` when no reader is registered.
pub fn query_action_center_toasts() -> Vec<ActionCenterToast> {
    let reader = *toast_reader_slot().read().unwrap_or_else(|e| e.into_inner());
    reader.map(|f| f()).unwrap_or_default()
}

/// Queries up to `max_items` rich Action Center toast notifications via the read-only reader
/// registered by `shell-app::os_services::wpn::wpndb`. Returns an empty `Vec` when `max_items == 0`
/// or no reader is registered.
pub fn query_action_center_toast_details(max_items: usize) -> Vec<ActionCenterToastDetail> {
    if max_items == 0 {
        return Vec::new();
    }
    let reader = *toast_detail_reader_slot()
        .read()
        .unwrap_or_else(|e| e.into_inner());
    reader.map(|f| f(max_items)).unwrap_or_default()
}

fn unescape_xml_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp + 1..];
        if let Some(semi) = rest.find(';') {
            let entity = &rest[..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &rest[semi + 1..];
            } else {
                out.push('&');
            }
        } else {
            out.push('&');
            break;
        }
    }
    out.push_str(rest);
    out
}

fn normalize_inline_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_xml_attr(tag_header: &str, attr_name: &str) -> Option<String> {
    let lower = tag_header.to_ascii_lowercase();
    let needle = attr_name.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find(&needle) {
        let start = search_from + rel;
        let prev_ok = start == 0
            || matches!(
                lower.as_bytes()[start - 1],
                b' ' | b'\t' | b'\r' | b'\n'
            );
        let after = start + needle.len();
        if !prev_ok {
            search_from = after;
            continue;
        }
        let rest_orig = &tag_header[after..];
        let trimmed = rest_orig.trim_start();
        let Some(after_eq) = trimmed.strip_prefix('=') else {
            search_from = after;
            continue;
        };
        let after_eq = after_eq.trim_start();
        let quote = after_eq.as_bytes().first().copied()?;
        if quote != b'"' && quote != b'\'' {
            search_from = after;
            continue;
        }
        let value_rest = &after_eq[1..];
        let end = value_rest.find(quote as char)?;
        return Some(unescape_xml_entities(&value_rest[..end]));
    }
    None
}

fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((hi << 4) | lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

/// Resolves a Windows Toast image URI (`file:///C:/...`, `ms-appdata:///local/...`, or raw local
/// filesystem path) into a normalized local file path when resolvable on disk.
pub fn resolve_toast_icon_uri(raw_uri: &str, owner_aumid_or_parent: Option<&str>) -> Option<String> {
    let trimmed = raw_uri.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return None;
    }
    if lower.starts_with("file:///") {
        let stripped = trimmed[8..].split('?').next().unwrap_or("");
        let decoded = percent_decode_utf8(stripped).replace('/', "\\");
        return (!decoded.is_empty()).then_some(decoded);
    }
    if lower.starts_with("file://") {
        let stripped = trimmed[7..].split('?').next().unwrap_or("");
        let decoded = percent_decode_utf8(stripped).replace('/', "\\");
        return (!decoded.is_empty()).then_some(decoded);
    }
    if lower.starts_with("ms-appdata:///") {
        let rel_all = trimmed[14..].split('?').next().unwrap_or("");
        let (bucket, sub) = rel_all.split_once('/')?;
        let state_dir = if bucket.eq_ignore_ascii_case("local") {
            "LocalState"
        } else if bucket.eq_ignore_ascii_case("temp") {
            "TempState"
        } else if bucket.eq_ignore_ascii_case("roaming") {
            "RoamingState"
        } else {
            return None;
        };
        let pfn = owner_aumid_or_parent?
            .split('!')
            .next()
            .map(str::trim)
            .filter(|s| s.contains('_'))?;
        let local_app = std::env::var_os("LOCALAPPDATA")?;
        let resolved = PathBuf::from(local_app)
            .join("Packages")
            .join(pfn)
            .join(state_dir)
            .join(percent_decode_utf8(sub).replace('/', "\\"));
        return Some(resolved.to_string_lossy().into_owned());
    }
    if lower.starts_with("ms-appx:") || lower.starts_with("ms-resource:") {
        return None;
    }
    let cleaned = trimmed.split('?').next().unwrap_or(trimmed).trim();
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

/// Parses structured text, attribution, activation `launch`/`activationType`, and `appLogoOverride`
/// image source from a Windows Toast XML `<toast>` payload.
pub fn parse_toast_xml_metadata(xml: &str) -> ToastXmlMetadata {
    let mut meta = ToastXmlMetadata::default();
    let lower = xml.to_ascii_lowercase();

    // 1. `<toast launch="..." activationType="...">`
    if let Some(toast_pos) = lower.find("<toast") {
        let after = toast_pos + 6;
        if let Some(rel_gt) = lower[after..].find('>') {
            let header = &xml[after..after + rel_gt];
            if let Some(launch) = extract_xml_attr(header, "launch") {
                meta.launch_arg = launch.trim().to_string();
            }
            if let Some(act_ty) = extract_xml_attr(header, "activationType") {
                meta.activation_type = act_ty.trim().to_string();
            }
        }
    }

    // 2. `<text ...>...</text>` (separating `placement="attribution"` from title/body).
    let mut parts: Vec<String> = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel_start) = lower[cursor..].find("<text") {
        let tag_start = cursor + rel_start;
        let after_name = tag_start + 5;
        let next_byte = lower.as_bytes().get(after_name).copied();
        if !matches!(next_byte, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            cursor = after_name;
            continue;
        }
        let Some(rel_gt) = lower[after_name..].find('>') else {
            break;
        };
        let open_end = after_name + rel_gt;
        if xml.as_bytes().get(open_end.saturating_sub(1)) == Some(&b'/') {
            cursor = open_end + 1;
            continue;
        }
        let header = &xml[after_name..open_end];
        let is_attribution = extract_xml_attr(header, "placement")
            .is_some_and(|p| p.eq_ignore_ascii_case("attribution"));

        let content_start = open_end + 1;
        let Some(rel_close) = lower[content_start..].find("</text>") else {
            break;
        };
        let content_end = content_start + rel_close;
        let decoded = unescape_xml_entities(&xml[content_start..content_end]);
        let cleaned = normalize_inline_whitespace(&decoded);
        if !cleaned.is_empty() {
            if is_attribution {
                if meta.attribution.is_empty() {
                    meta.attribution = cleaned;
                }
            } else {
                parts.push(cleaned);
            }
        }
        cursor = content_end + 7;
    }

    match parts.len() {
        0 => {}
        1 => {
            meta.title = parts.remove(0);
        }
        _ => {
            meta.title = parts.remove(0);
            meta.body = parts.join(" · ");
        }
    }

    // 3. `<image ... src="..."/>` (prefer `placement="appLogoOverride"`).
    let mut fallback_img: Option<String> = None;
    let mut img_cursor = 0usize;
    while let Some(rel_start) = lower[img_cursor..].find("<image") {
        let tag_start = img_cursor + rel_start;
        let after_name = tag_start + 6;
        let next_byte = lower.as_bytes().get(after_name).copied();
        if !matches!(next_byte, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            img_cursor = after_name;
            continue;
        }
        let Some(rel_gt) = lower[after_name..].find('>') else {
            break;
        };
        let open_end = after_name + rel_gt;
        let header = &xml[after_name..open_end];
        if let Some(src) = extract_xml_attr(header, "src")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            let placement = extract_xml_attr(header, "placement").unwrap_or_default();
            if placement.eq_ignore_ascii_case("appLogoOverride") {
                meta.logo_override_path = Some(src);
                break;
            }
            if !placement.eq_ignore_ascii_case("hero") && fallback_img.is_none() {
                fallback_img = Some(src);
            }
        }
        img_cursor = open_end + 1;
    }
    if meta.logo_override_path.is_none() {
        meta.logo_override_path = fallback_img;
    }

    meta
}

/// Extracts `(title, body)` from a Windows Toast XML payload (`<toast>...<text>...</text>...</toast>`).
pub fn parse_toast_xml_texts(xml: &str) -> (String, String) {
    let meta = parse_toast_xml_metadata(xml);
    (meta.title, meta.body)
}

/// Derives a clean, human-readable application name from a Windows `NotificationHandler.PrimaryId`
/// (AUMID, executable path, or reverse-DNS app identifier).
pub fn friendly_app_name_from_primary_id(primary_id: &str) -> String {
    let trimmed = primary_id.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("sechealthui") || lower.contains("windowsdefender") {
        return "Windows Security".to_string();
    }
    if lower.contains("windows.systemtoast.securityandmaintenance") {
        return "Windows Security".to_string();
    }
    if lower.contains("windows.systemtoast") {
        return "Windows".to_string();
    }
    // Path-like PrimaryId (e.g. `C:\...\WeChat.exe` or `{GUID}\...\app.exe`).
    if trimmed.contains('\\') || trimmed.contains('/') {
        let leaf = trimmed
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(trimmed)
            .trim();
        let stem = leaf
            .strip_suffix(".exe")
            .or_else(|| leaf.strip_suffix(".EXE"))
            .unwrap_or(leaf)
            .trim();
        if !stem.is_empty() {
            return stem.to_string();
        }
    }
    // Packaged AUMID (`PackageFamilyName!AppId`): strip publisher hash `_xxxxxxxxxxxxx`.
    let base = trimmed.split('!').next().unwrap_or(trimmed);
    let without_hash = match base.rsplit_once('_') {
        Some((prefix, suffix))
            if suffix.len() >= 10 && suffix.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            prefix
        }
        _ => base,
    };
    let tail = without_hash
        .split('.')
        .rfind(|seg| !seg.is_empty() && !seg.eq_ignore_ascii_case("app"))
        .unwrap_or(without_hash)
        .trim();
    if tail.is_empty() {
        trimmed.to_string()
    } else {
        tail.to_string()
    }
}

/// Persistent per-app "last viewed" FILETIME watermark store preventing historical toasts from
/// leaving permanent phantom badges on Dock icons.
#[derive(Debug, Clone)]
pub struct BadgeSeenStore {
    path: PathBuf,
    seen_map: HashMap<String, i64>,
    baseline_filetime: i64,
}

impl Default for BadgeSeenStore {
    fn default() -> Self {
        Self::in_memory(current_windows_filetime())
    }
}

impl BadgeSeenStore {
    /// Creates a non-persisted store (for unit tests) initialized at `baseline_filetime`.
    pub fn in_memory(baseline_filetime: i64) -> Self {
        let mut seen_map = HashMap::new();
        seen_map.insert("*".to_string(), baseline_filetime);
        Self {
            path: PathBuf::new(),
            seen_map,
            baseline_filetime,
        }
    }

    /// Returns the default `%APPDATA%\rune-mac-shell\badge_seen.json` path.
    pub fn default_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(
            PathBuf::from(appdata)
                .join("rune-mac-shell")
                .join("badge_seen.json"),
        )
    }

    /// Loads watermarks from `%APPDATA%\rune-mac-shell\badge_seen.json`, seeding `"*"` to the
    /// current UTC FILETIME if absent so pre-existing toasts do not trigger initial false badges.
    pub fn load_or_init() -> Self {
        let path = Self::default_path()
            .unwrap_or_else(|| PathBuf::from("rune-mac-shell-badge-seen.json"));
        Self::load_or_init_at(path)
    }

    /// Loads or initializes watermark storage at `path`.
    pub fn load_or_init_at(path: PathBuf) -> Self {
        let mut seen_map = std::fs::read_to_string(&path)
            .ok()
            .and_then(|txt| decode_seen_map_json(&txt))
            .unwrap_or_default();
        let baseline_filetime = match seen_map.get_key_value("*") {
            Some((_, &ts)) => ts,
            None => {
                let now = current_windows_filetime();
                seen_map.insert("*".to_string(), now);
                now
            }
        };
        let store = Self {
            path,
            seen_map,
            baseline_filetime,
        };
        let _ = store.save();
        store
    }

    fn save(&self) -> Result<()> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        atomic_write_json_file(
            &self.path,
            &encode_seen_map_json(&self.seen_map),
            "badge_seen.json",
        )
    }

    /// Returns the watermark FILETIME for `app_key`, falling back to startup `"*"` baseline.
    pub fn seen_at(&self, app_key: &str) -> i64 {
        let norm = app_key.trim().to_ascii_lowercase();
        self.seen_map
            .get_key_value(&norm)
            .map(|(_, &ts)| ts)
            .unwrap_or(self.baseline_filetime)
    }

    /// Records `now_filetime` as viewed for `app_key` and persists atomically if advanced.
    pub fn mark_seen(&mut self, app_key: &str, now_filetime: i64) {
        let norm = app_key.trim().to_ascii_lowercase();
        if norm.is_empty() || norm == "*" {
            return;
        }
        let prev = self
            .seen_map
            .get_key_value(&norm)
            .map(|(_, &ts)| ts)
            .unwrap_or(0);
        if now_filetime > prev {
            self.seen_map.insert(norm, now_filetime);
            let _ = self.save();
        }
    }

    /// Counts unseen Action Center toasts matching `app_id` (and/or optional `exe_stem`).
    pub fn count_unseen_for_app(
        &self,
        app_id: &str,
        exe_stem: Option<&str>,
        toasts: &[ActionCenterToast],
    ) -> u32 {
        if toasts.is_empty() {
            return 0;
        }
        let norm_id = app_id.trim().to_ascii_lowercase();
        let cutoff_id = self.seen_at(&norm_id);
        let stem_lower = exe_stem
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| s.len() >= 3);
        let cutoff = match &stem_lower {
            Some(st) => cutoff_id.max(self.seen_at(st)),
            None => cutoff_id,
        };
        let pkg_prefix = norm_id
            .split_once('!')
            .map(|(pkg, _)| pkg)
            .filter(|pkg| !pkg.is_empty());

        let mut count: u32 = 0;
        for t in toasts {
            if t.arrival_time <= cutoff {
                continue;
            }
            let tid = t.app_id.trim().to_ascii_lowercase();
            let matched = tid == norm_id
                || pkg_prefix.is_some_and(|pkg| tid.starts_with(pkg))
                || stem_lower.as_deref().is_some_and(|st| {
                    tid == st
                        || tid.ends_with(&format!("\\{st}.exe"))
                        || tid.ends_with(&format!("\\{st}"))
                });
            if matched {
                count = count.saturating_add(1);
            }
        }
        count.min(999)
    }
}

/// Computes the combined unread badge count for a Dock app from both its live window titles
/// and unseen Action Center toasts.
pub fn compute_unread_badge_count(
    window_titles: &[&str],
    app_id: &str,
    exe_stem: Option<&str>,
    toasts: &[ActionCenterToast],
    seen: &BadgeSeenStore,
) -> u32 {
    let title_max = window_titles
        .iter()
        .map(|t| parse_unread_count_from_title(t))
        .max()
        .unwrap_or(0);
    let toast_cnt = seen.count_unseen_for_app(app_id, exe_stem, toasts);
    title_max.max(toast_cnt).min(999)
}

fn encode_seen_map_json(map: &HashMap<String, i64>) -> String {
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    let mut out = String::from("{\n");
    for (idx, k) in keys.iter().enumerate() {
        out.push_str("  ");
        json_escape_str(k, &mut out);
        let val = map.get_key_value(*k).map(|(_, &v)| v).unwrap_or(0);
        out.push_str(&format!(": {val}"));
        if idx + 1 < keys.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("}\n");
    out
}

fn decode_seen_map_json(input: &str) -> Option<HashMap<String, i64>> {
    let trimmed = input.trim().trim_start_matches('\u{feff}');
    let inner = trimmed.strip_prefix('{')?.strip_suffix('}')?.trim();
    let mut out = HashMap::new();
    if inner.is_empty() {
        return Some(out);
    }
    for line in inner.split(',') {
        let pair = line.trim();
        if pair.is_empty() {
            continue;
        }
        let (raw_k, raw_v) = pair.split_once(':')?;
        let key = raw_k
            .trim()
            .strip_prefix('"')?
            .strip_suffix('"')?
            .replace("\\\\", "\\")
            .replace("\\\"", "\"")
            .to_ascii_lowercase();
        let val = raw_v.trim().parse::<i64>().ok()?;
        out.insert(key, val);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    static HOOK_TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    #[test]
    fn title_unread_count_parser_handles_leading_trailing_and_rejects_years() {
        assert_eq!(parse_unread_count_from_title("(3) Slack - Workspace"), 3);
        assert_eq!(parse_unread_count_from_title("(99+) WhatsApp"), 99);
        assert_eq!(parse_unread_count_from_title("微信 (12)"), 12);
        assert_eq!(parse_unread_count_from_title("[7] Inbox"), 7);
        assert_eq!(parse_unread_count_from_title("Report (2026)"), 0);
        assert_eq!(parse_unread_count_from_title("Normal Window Title"), 0);
    }

    #[test]
    fn badge_seen_store_roundtrip_and_unseen_toast_filtering() {
        let tmp =
            std::env::temp_dir().join(format!("rune-badge-seen-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);

        let mut store = BadgeSeenStore::load_or_init_at(tmp.clone());
        let base = store.seen_at("*");
        assert!(base > FILETIME_UNIX_EPOCH_TICKS);

        let toasts = vec![
            ActionCenterToast {
                app_id: "com.tinyspeck.slackdesktop".into(),
                arrival_time: base - 10,
            },
            ActionCenterToast {
                app_id: "com.tinyspeck.slackdesktop".into(),
                arrival_time: base + 100,
            },
            ActionCenterToast {
                app_id: "com.tinyspeck.slackdesktop".into(),
                arrival_time: base + 200,
            },
        ];

        assert_eq!(
            compute_unread_badge_count(
                &["(1) Slack"],
                "com.tinyspeck.slackdesktop",
                Some("slack"),
                &toasts,
                &store
            ),
            2
        );

        store.mark_seen("com.tinyspeck.slackdesktop", base + 250);
        assert_eq!(
            store.count_unseen_for_app("com.tinyspeck.slackdesktop", Some("slack"), &toasts),
            0
        );

        let reloaded = BadgeSeenStore::load_or_init_at(tmp.clone());
        assert_eq!(
            reloaded.seen_at("com.tinyspeck.slackdesktop"),
            base + 250
        );
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn action_center_reader_hooks_default_empty_and_delegate_when_registered() {
        let _guard = HOOK_TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        struct ResetHooks;
        impl Drop for ResetHooks {
            fn drop(&mut self) {
                register_action_center_toast_reader(None);
                register_action_center_toast_detail_reader(None);
            }
        }
        let _reset = ResetHooks;

        register_action_center_toast_reader(None);
        register_action_center_toast_detail_reader(None);
        assert!(query_action_center_toasts().is_empty());
        assert!(query_action_center_toast_details(20).is_empty());

        fn mock_toasts() -> Vec<ActionCenterToast> {
            vec![ActionCenterToast {
                app_id: "demo.app".into(),
                arrival_time: 123_456,
            }]
        }
        fn mock_details(limit: usize) -> Vec<ActionCenterToastDetail> {
            vec![ActionCenterToastDetail {
                id: limit as u32,
                app_id: "demo.app".into(),
                parent_id: None,
                app_name: "Demo".into(),
                attribution: String::new(),
                title: "Hello".into(),
                body: "World".into(),
                launch_arg: String::new(),
                activation_type: "foreground".into(),
                logo_override_path: None,
                arrival_time: 123_456,
                arrival_unix_secs: 0,
            }]
        }

        register_action_center_toast_reader(Some(mock_toasts));
        register_action_center_toast_detail_reader(Some(mock_details));

        let toasts = query_action_center_toasts();
        assert_eq!(toasts.len(), 1);
        assert_eq!(toasts[0].app_id, "demo.app");

        assert!(query_action_center_toast_details(0).is_empty());
        let details = query_action_center_toast_details(15);
        assert_eq!(details.len(), 1);
        assert_eq!(details[0].id, 15);
    }

    #[test]
    fn toast_xml_parser_and_app_name_cleaner_handle_entities_and_aumids() {
        let xml = r#"<toast launch="ntqq-notification://open?a=1&amp;b=2" activationType="protocol"><visual><binding template="ToastGeneric"><text id="1">Build &amp; Tests</text><text id="2">141/141 passed &lt;ok&gt;</text><text placement="attribution">通过 Microsoft Edge</text><text/><text>Line 3</text><image placement="appLogoOverride" hint-crop="circle" src="file:///C:/Users/demo/My%20Avatar.png"/></binding></visual></toast>"#;
        let meta = parse_toast_xml_metadata(xml);
        assert_eq!(meta.title, "Build & Tests");
        assert_eq!(meta.body, "141/141 passed <ok> · Line 3");
        assert_eq!(meta.attribution, "通过 Microsoft Edge");
        assert_eq!(meta.launch_arg, "ntqq-notification://open?a=1&b=2");
        assert_eq!(meta.activation_type, "protocol");
        assert_eq!(
            resolve_toast_icon_uri(meta.logo_override_path.as_deref().unwrap(), None).as_deref(),
            Some(r"C:\Users\demo\My Avatar.png")
        );

        let (title, body) = parse_toast_xml_texts(xml);
        assert_eq!(title, "Build & Tests");
        assert_eq!(body, "141/141 passed <ok> · Line 3");

        assert_eq!(
            friendly_app_name_from_primary_id(
                "Microsoft.Windows.SecHealthUI_cw5n1h2txyewy!SecHealthUI"
            ),
            "Windows Security"
        );
        assert_eq!(
            friendly_app_name_from_primary_id(r"C:\Program Files\Tencent\WeChat\WeChat.exe"),
            "WeChat"
        );
        assert_eq!(
            friendly_app_name_from_primary_id("com.squirrel.Discord.Discord"),
            "Discord"
        );
        assert!(filetime_to_unix_secs(current_windows_filetime()) > 1_700_000_000);
    }
}
