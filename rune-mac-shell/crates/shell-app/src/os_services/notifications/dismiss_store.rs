//! Persistent `NotificationDismissStore` (`%APPDATA%\rune-mac-shell\notifications_dismissed.json`)
//! preventing Clear-All, group dismiss, and single dismiss bounce-back across refreshes and restarts.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use shell_win32::current_windows_filetime;

use super::types::SystemNotificationItem;

/// Maximum number of individual dismissed IDs persisted in `notifications_dismissed.json`.
const MAX_PERSISTED_DISMISSED_IDS: usize = 1024;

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

pub(super) fn dismiss_store() -> &'static Mutex<NotificationDismissStore> {
    DISMISS_STORE.get_or_init(|| Mutex::new(NotificationDismissStore::load_default()))
}

pub(super) fn filter_with_dismiss_store(
    items: Vec<SystemNotificationItem>,
) -> Vec<SystemNotificationItem> {
    let store = dismiss_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    items
        .into_iter()
        .filter(|it| !store.is_dismissed(it.id, &it.group_key, it.creation_filetime))
        .collect()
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
