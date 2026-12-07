use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::window_tracker::{PinnedShortcut, normalize_app_id, normalize_path_key};
use crate::{Result, ShellWin32Error, is_process_shutting_down};

use super::json::{JsonCursor, atomic_write_json_file, json_escape_str};

/// Maximum number of recently quit unpinned applications retained in [`RecentAppStore`].
pub const MAX_RECENT_APPS: usize = 3;

/// Default background write-coalescing debounce window for [`RecentAppStore`] (`300 ms`).
pub const RECENT_STORE_SAVE_DEBOUNCE_MS: u64 = 300;

/// Maximum number of recently launched applications retained in [`AppsRecentStore`].
pub const MAX_APPS_LAUNCHER_RECENTS: usize = 6;

/// Canonical virtual `app_id` for the pinnable Dock Apps Launcher slot.
pub const APPS_LAUNCHER_APP_ID: &str = "rune:apps";

/// Persisted metadata for a recently quit unpinned application displayed in the Dock Recent Apps zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentAppRecord {
    pub app_id: String,
    pub title: String,
    pub exe_path: Option<PathBuf>,
    pub launch_path: Option<PathBuf>,
}

fn recent_matches_pin(rec: &RecentAppRecord, pin: &PinnedShortcut) -> bool {
    let rec_id = normalize_app_id(&rec.app_id);
    let pin_id = normalize_app_id(&pin.app_id);
    if !rec_id.is_empty() && !pin_id.is_empty() && rec_id == pin_id {
        return true;
    }
    let rec_has_profile = rec_id.contains("::profile=");
    let pin_has_profile = pin
        .profile_directory
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || pin_id.contains("::profile=");
    if rec_has_profile || pin_has_profile {
        return false;
    }
    if let (Some(re), Some(pe)) = (rec.exe_path.as_deref(), pin.exe_path.as_deref()) {
        let rk = normalize_path_key(re);
        let pk = normalize_path_key(pe);
        if !rk.is_empty() && rk == pk {
            return true;
        }
    }
    false
}

fn recents_same_identity(a: &RecentAppRecord, b: &RecentAppRecord) -> bool {
    let a_id = normalize_app_id(&a.app_id);
    let b_id = normalize_app_id(&b.app_id);
    if !a_id.is_empty() && !b_id.is_empty() && a_id == b_id {
        return true;
    }
    if a_id.contains("::profile=") || b_id.contains("::profile=") {
        return false;
    }
    if let (Some(ae), Some(be)) = (a.exe_path.as_deref(), b.exe_path.as_deref()) {
        let ak = normalize_path_key(ae);
        let bk = normalize_path_key(be);
        if !ak.is_empty() && ak == bk {
            return true;
        }
    }
    false
}

/// Serializes recent applications into formatted UTF-8 JSON.
pub fn encode_recents_json(recents: &[RecentAppRecord]) -> String {
    let mut out = String::from("[\n");
    for (idx, rec) in recents.iter().take(MAX_RECENT_APPS).enumerate() {
        out.push_str("  {\n");
        out.push_str("    \"app_id\": ");
        json_escape_str(&rec.app_id, &mut out);
        out.push_str(",\n    \"title\": ");
        json_escape_str(&rec.title, &mut out);
        out.push_str(",\n    \"exe_path\": ");
        match &rec.exe_path {
            Some(p) => json_escape_str(&p.to_string_lossy(), &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\n    \"launch_path\": ");
        match &rec.launch_path {
            Some(p) => json_escape_str(&p.to_string_lossy(), &mut out),
            None => out.push_str("null"),
        }
        out.push_str("\n  }");
        if idx + 1 < recents.len().min(MAX_RECENT_APPS) {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("]\n");
    out
}

/// Parses recent applications from UTF-8 JSON produced by [`encode_recents_json`], deduplicating by
/// normalized `app_id` and capping to [`MAX_RECENT_APPS`].
pub fn decode_recents_json(input: &str) -> Result<Vec<RecentAppRecord>> {
    let mut cur = JsonCursor::new(input);
    cur.expect_byte(b'[')?;
    let mut out: Vec<RecentAppRecord> = Vec::new();
    if cur.peek() == Some(b']') {
        return Ok(out);
    }

    loop {
        cur.expect_byte(b'{')?;
        let mut app_id = String::new();
        let mut title = String::new();
        let mut exe_path: Option<PathBuf> = None;
        let mut launch_path: Option<PathBuf> = None;

        if cur.peek() != Some(b'}') {
            loop {
                let key = cur.parse_string()?;
                cur.expect_byte(b':')?;
                match key.as_str() {
                    "app_id" => app_id = cur.parse_string()?,
                    "title" => title = cur.parse_string()?,
                    "exe_path" => exe_path = cur.parse_optional_string()?.map(PathBuf::from),
                    "launch_path" => launch_path = cur.parse_optional_string()?.map(PathBuf::from),
                    _ => cur.skip_unknown_value()?,
                }
                match cur.peek() {
                    Some(b',') => cur.pos += 1,
                    Some(b'}') => break,
                    _ => {
                        return Err(ShellWin32Error::InvalidState(
                            "expected ',' or '}' in recent app object".into(),
                        ));
                    }
                }
            }
        }
        cur.expect_byte(b'}')?;

        let trimmed_id = app_id.trim().to_string();
        if !trimmed_id.is_empty() && out.len() < MAX_RECENT_APPS {
            let candidate = RecentAppRecord {
                app_id: trimmed_id,
                title,
                exe_path,
                launch_path,
            };
            if !out.iter().any(|existing| recents_same_identity(existing, &candidate)) {
                out.push(candidate);
            }
        }

        match cur.peek() {
            Some(b',') => cur.pos += 1,
            Some(b']') => break,
            _ => {
                return Err(ShellWin32Error::InvalidState(
                    "expected ',' or ']' in recent apps array".into(),
                ));
            }
        }
    }

    Ok(out)
}

struct AsyncRecentWriterInner {
    pending_json: Option<String>,
    scheduled_gen: u64,
    written_gen: u64,
    deadline: Option<Instant>,
    flush_requested: bool,
    shutdown: bool,
    worker_started: bool,
    last_error: Option<ShellWin32Error>,
}

struct AsyncRecentWriterState {
    path: PathBuf,
    debounce: Duration,
    inner: Mutex<AsyncRecentWriterInner>,
    cv: Condvar,
}

struct AsyncRecentDiskWriter {
    state: Arc<AsyncRecentWriterState>,
    worker_handle: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for AsyncRecentDiskWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AsyncRecentDiskWriter")
            .field("path", &self.state.path)
            .field("debounce_ms", &self.state.debounce.as_millis())
            .finish()
    }
}

impl AsyncRecentDiskWriter {
    fn new(path: PathBuf, debounce: Duration) -> Self {
        Self {
            state: Arc::new(AsyncRecentWriterState {
                path,
                debounce,
                inner: Mutex::new(AsyncRecentWriterInner {
                    pending_json: None,
                    scheduled_gen: 0,
                    written_gen: 0,
                    deadline: None,
                    flush_requested: false,
                    shutdown: false,
                    worker_started: false,
                    last_error: None,
                }),
                cv: Condvar::new(),
            }),
            worker_handle: Mutex::new(None),
        }
    }

    fn ensure_worker_started_locked(&self, guard: &mut AsyncRecentWriterInner) {
        if guard.worker_started || guard.shutdown {
            return;
        }
        let state_clone = Arc::clone(&self.state);
        if let Ok(handle) = std::thread::Builder::new()
            .name("shell-win32-recent-store-writer".into())
            .spawn(move || run_recent_store_writer_loop(state_clone))
        {
            guard.worker_started = true;
            if let Ok(mut slot) = self.worker_handle.lock() {
                *slot = Some(handle);
            }
        }
    }

    /// Schedules a debounced asynchronous atomic write on the background thread (zero disk I/O on
    /// the calling thread).
    fn schedule_write(&self, json: String) {
        let mut guard = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending_json = Some(json);
        guard.scheduled_gen = guard.scheduled_gen.saturating_add(1);
        guard.deadline = Some(Instant::now() + self.state.debounce);
        self.ensure_worker_started_locked(&mut guard);
        self.state.cv.notify_all();
    }

    /// Flushes any pending debounced write synchronously and waits until it hits disk.
    fn flush(&self) -> Result<()> {
        let mut guard = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
        let target_gen = guard.scheduled_gen;
        if guard.pending_json.is_none() && guard.written_gen >= target_gen {
            return guard.last_error.clone().map_or(Ok(()), Err);
        }
        if !guard.worker_started {
            if let Some(json) = guard.pending_json.take() {
                guard.deadline = None;
                drop(guard);
                let res = atomic_write_json_file(&self.state.path, &json, "dock_recents.json");
                let mut g = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
                g.written_gen = g.written_gen.max(target_gen);
                g.last_error = res.as_ref().err().cloned();
                self.state.cv.notify_all();
                return res;
            }
            return Ok(());
        }
        guard.flush_requested = true;
        self.state.cv.notify_all();
        while guard.written_gen < target_gen && !guard.shutdown {
            guard = self.state.cv.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        guard.last_error.clone().map_or(Ok(()), Err)
    }

    /// Persists `json` immediately and atomically without racing with the background writer.
    fn save_now(&self, json: String) -> Result<()> {
        let mut guard = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.worker_started {
            guard.pending_json = None;
            guard.deadline = None;
            guard.scheduled_gen = guard.scheduled_gen.saturating_add(1);
            let target_gen = guard.scheduled_gen;
            drop(guard);
            let res = atomic_write_json_file(&self.state.path, &json, "dock_recents.json");
            let mut g = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.written_gen = g.written_gen.max(target_gen);
            g.last_error = res.as_ref().err().cloned();
            return res;
        }
        guard.pending_json = Some(json);
        guard.scheduled_gen = guard.scheduled_gen.saturating_add(1);
        guard.deadline = None;
        guard.flush_requested = true;
        let target_gen = guard.scheduled_gen;
        self.state.cv.notify_all();
        while guard.written_gen < target_gen && !guard.shutdown {
            guard = self.state.cv.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        guard.last_error.clone().map_or(Ok(()), Err)
    }
}

impl Drop for AsyncRecentDiskWriter {
    fn drop(&mut self) {
        if is_process_shutting_down() {
            return;
        }
        {
            let mut guard = self.state.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.shutdown = true;
            guard.flush_requested = true;
            self.state.cv.notify_all();
        }
        if let Ok(mut slot) = self.worker_handle.lock()
            && let Some(handle) = slot.take()
        {
            let _ = handle.join();
        }
    }
}

fn run_recent_store_writer_loop(state: Arc<AsyncRecentWriterState>) {
    loop {
        let payload = {
            let mut guard = state.inner.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if guard.pending_json.is_none() {
                    if guard.shutdown {
                        return;
                    }
                    guard = state.cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                if guard.shutdown || guard.flush_requested {
                    let target_gen = guard.scheduled_gen;
                    let json = guard.pending_json.take().unwrap_or_default();
                    guard.deadline = None;
                    guard.flush_requested = false;
                    break (target_gen, json);
                }
                let now = Instant::now();
                let target = guard.deadline.unwrap_or(now);
                if now >= target {
                    let target_gen = guard.scheduled_gen;
                    let json = guard.pending_json.take().unwrap_or_default();
                    guard.deadline = None;
                    break (target_gen, json);
                }
                let wait_for = target.saturating_duration_since(now);
                let (next_guard, _) = state
                    .cv
                    .wait_timeout(guard, wait_for)
                    .unwrap_or_else(|e| e.into_inner());
                guard = next_guard;
            }
        };

        let (target_gen, json) = payload;
        let res = atomic_write_json_file(&state.path, &json, "dock_recents.json");
        {
            let mut guard = state.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.written_gen = guard.written_gen.max(target_gen);
            guard.last_error = res.err();
            state.cv.notify_all();
        }
    }
}

/// Persistent MRU store of up to [`MAX_RECENT_APPS`] (3) recently quit unpinned applications
/// backed by `%APPDATA%\rune-mac-shell\dock_recents.json`.
///
/// Mutating operations (`record_quit`, `prune_pinned`, `remove`, `clear`) update in-memory state
/// immediately and coalesce disk persistence onto a lazy background writer thread (`300 ms`
/// debounce) so window-close callbacks perform zero synchronous disk I/O. Dropping the store
/// flushes any pending write gracefully; callers and tests may also invoke [`Self::flush`] or
/// [`Self::save_now`].
#[derive(Debug, Clone)]
pub struct RecentAppStore {
    path: PathBuf,
    recents: Vec<RecentAppRecord>,
    writer: Arc<AsyncRecentDiskWriter>,
}

impl RecentAppStore {
    /// Returns the default `%APPDATA%\rune-mac-shell\dock_recents.json` storage path.
    pub fn default_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(
            PathBuf::from(appdata)
                .join("rune-mac-shell")
                .join("dock_recents.json"),
        )
    }

    /// Loads recent apps from `%APPDATA%\rune-mac-shell\dock_recents.json`, or starts empty.
    pub fn load_or_empty() -> Self {
        let path = Self::default_path()
            .unwrap_or_else(|| PathBuf::from("rune-mac-shell-dock-recents.json"));
        Self::load_or_empty_at(path)
    }

    /// Loads recent apps from a custom `path`, or initializes an empty list without disk I/O.
    pub fn load_or_empty_at(path: PathBuf) -> Self {
        Self::load_or_empty_with_debounce(path, Duration::from_millis(RECENT_STORE_SAVE_DEBOUNCE_MS))
    }

    pub(crate) fn load_or_empty_with_debounce(path: PathBuf, debounce: Duration) -> Self {
        let recents = if path.exists()
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(recents) = decode_recents_json(&text)
        {
            recents
        } else {
            Vec::new()
        };
        let writer = Arc::new(AsyncRecentDiskWriter::new(path.clone(), debounce));
        Self {
            path,
            recents,
            writer,
        }
    }

    /// Atomically persists the current recent applications list to disk synchronously.
    pub fn save_now(&self) -> Result<()> {
        self.writer.save_now(encode_recents_json(&self.recents))
    }

    /// Alias for [`Self::save_now`] retained for backward compatibility.
    pub fn save(&self) -> Result<()> {
        self.save_now()
    }

    /// Immediately flushes any pending debounced asynchronous disk write and waits for completion.
    pub fn flush(&self) -> Result<()> {
        self.writer.flush()
    }

    fn schedule_async_save(&self) {
        self.writer
            .schedule_write(encode_recents_json(&self.recents));
    }

    /// Records a recently quit unpinned app in MRU order (index 0 = most recent), deduplicated by
    /// `app_id` and capped at [`MAX_RECENT_APPS`].
    ///
    /// Updates in-memory state synchronously and schedules a debounced (`300 ms`) background disk
    /// write (zero synchronous disk I/O on the calling thread).
    ///
    /// If `record` matches any shortcut in `pinned`, it is NOT added (and any stale matching
    /// recent entry is pruned), returning `Ok(false)`.
    pub fn record_quit(
        &mut self,
        mut record: RecentAppRecord,
        pinned: &[PinnedShortcut],
    ) -> Result<bool> {
        record.app_id = record.app_id.trim().to_string();
        if record.app_id.is_empty() {
            return Ok(false);
        }

        let prev = self.recents.clone();
        if pinned.iter().any(|p| recent_matches_pin(&record, p)) {
            self.recents.retain(|r| !recents_same_identity(r, &record));
            if self.recents != prev {
                self.schedule_async_save();
            }
            return Ok(false);
        }

        self.recents.retain(|r| {
            !recents_same_identity(r, &record) && !pinned.iter().any(|p| recent_matches_pin(r, p))
        });
        self.recents.insert(0, record);
        self.recents.truncate(MAX_RECENT_APPS);

        if self.recents == prev {
            return Ok(false);
        }
        self.schedule_async_save();
        Ok(true)
    }

    /// Prunes any recent entries that now belong to `pinned`, scheduling async persistence if changed.
    pub fn prune_pinned(&mut self, pinned: &[PinnedShortcut]) -> Result<bool> {
        let prev_len = self.recents.len();
        self.recents
            .retain(|r| !pinned.iter().any(|p| recent_matches_pin(r, p)));
        if self.recents.len() == prev_len {
            return Ok(false);
        }
        self.schedule_async_save();
        Ok(true)
    }

    /// Removes a recent app by `app_id` (case-insensitive) and schedules async persistence if removed.
    pub fn remove(&mut self, app_id: &str) -> Result<bool> {
        let target = normalize_app_id(app_id);
        if target.is_empty() {
            return Ok(false);
        }
        let prev_len = self.recents.len();
        self.recents.retain(|r| {
            let id_match = normalize_app_id(&r.app_id) == target;
            let exe_match = r
                .exe_path
                .as_deref()
                .is_some_and(|e| normalize_path_key(e) == target);
            !(id_match || exe_match)
        });
        if self.recents.len() == prev_len {
            return Ok(false);
        }
        self.schedule_async_save();
        Ok(true)
    }

    /// Clears all recent apps and schedules async persistence if non-empty.
    pub fn clear(&mut self) -> Result<bool> {
        if self.recents.is_empty() {
            return Ok(false);
        }
        self.recents.clear();
        self.schedule_async_save();
        Ok(true)
    }

    /// Returns the MRU-ordered slice of recent applications (`len() <= 3`).
    pub fn recents(&self) -> &[RecentAppRecord] {
        &self.recents
    }

    /// Returns the backing JSON file path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Persisted recently launched application entry shown in the Apps Launcher's Recent row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppsRecentRecord {
    pub id: String,
    pub title: String,
    pub launch_path: Option<PathBuf>,
    pub icon_path: Option<PathBuf>,
    pub aumid: Option<String>,
}

fn apps_recent_same_identity(a: &AppsRecentRecord, b: &AppsRecentRecord) -> bool {
    let a_id = normalize_app_id(&a.id);
    let b_id = normalize_app_id(&b.id);
    if !a_id.is_empty() && !b_id.is_empty() && a_id == b_id {
        return true;
    }
    if let (Some(aa), Some(ba)) = (a.aumid.as_deref(), b.aumid.as_deref()) {
        let aa_t = aa.trim();
        let ba_t = ba.trim();
        if !aa_t.is_empty() && aa_t.eq_ignore_ascii_case(ba_t) {
            return true;
        }
    }
    if let (Some(al), Some(bl)) = (a.launch_path.as_deref(), b.launch_path.as_deref()) {
        let ak = normalize_path_key(al);
        let bk = normalize_path_key(bl);
        if !ak.is_empty() && ak == bk {
            return true;
        }
    }
    false
}

/// Serializes up to [`MAX_APPS_LAUNCHER_RECENTS`] (6) recent Apps Launcher items into UTF-8 JSON.
pub fn encode_apps_recent_json(items: &[AppsRecentRecord]) -> String {
    let cap = items.len().min(MAX_APPS_LAUNCHER_RECENTS);
    let mut out = String::from("[\n");
    for (idx, rec) in items.iter().take(cap).enumerate() {
        out.push_str("  {\n");
        out.push_str("    \"id\": ");
        json_escape_str(&rec.id, &mut out);
        out.push_str(",\n    \"title\": ");
        json_escape_str(&rec.title, &mut out);
        out.push_str(",\n    \"launch_path\": ");
        match &rec.launch_path {
            Some(p) => json_escape_str(&p.to_string_lossy(), &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\n    \"icon_path\": ");
        match &rec.icon_path {
            Some(p) => json_escape_str(&p.to_string_lossy(), &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\n    \"aumid\": ");
        match &rec.aumid {
            Some(a) => json_escape_str(a, &mut out),
            None => out.push_str("null"),
        }
        out.push_str("\n  }");
        if idx + 1 < cap {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("]\n");
    out
}

/// Parses recent Apps Launcher items from UTF-8 JSON, deduplicating by identity and capping at
/// [`MAX_APPS_LAUNCHER_RECENTS`] (6). Missing `"aumid"` fields default cleanly to `None` for
/// backward compatibility with older `apps_recent.json` files.
pub fn decode_apps_recent_json(input: &str) -> Result<Vec<AppsRecentRecord>> {
    let mut cur = JsonCursor::new(input);
    cur.expect_byte(b'[')?;
    let mut out: Vec<AppsRecentRecord> = Vec::new();
    if cur.peek() == Some(b']') {
        return Ok(out);
    }

    loop {
        cur.expect_byte(b'{')?;
        let mut id = String::new();
        let mut title = String::new();
        let mut launch_path: Option<PathBuf> = None;
        let mut icon_path: Option<PathBuf> = None;
        let mut aumid: Option<String> = None;

        if cur.peek() != Some(b'}') {
            loop {
                let key = cur.parse_string()?;
                cur.expect_byte(b':')?;
                match key.as_str() {
                    "id" => id = cur.parse_string()?,
                    "title" => title = cur.parse_string()?,
                    "launch_path" => launch_path = cur.parse_optional_string()?.map(PathBuf::from),
                    "icon_path" => icon_path = cur.parse_optional_string()?.map(PathBuf::from),
                    "aumid" => {
                        aumid = cur
                            .parse_optional_string()?
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty());
                    }
                    _ => cur.skip_unknown_value()?,
                }
                match cur.peek() {
                    Some(b',') => cur.pos += 1,
                    Some(b'}') => break,
                    _ => {
                        return Err(ShellWin32Error::InvalidState(
                            "expected ',' or '}' in apps_recent object".into(),
                        ));
                    }
                }
            }
        }
        cur.expect_byte(b'}')?;

        let trimmed_id = id.trim().to_string();
        if !trimmed_id.is_empty() && out.len() < MAX_APPS_LAUNCHER_RECENTS {
            let candidate = AppsRecentRecord {
                id: trimmed_id,
                title,
                launch_path,
                icon_path,
                aumid,
            };
            if !out
                .iter()
                .any(|existing| apps_recent_same_identity(existing, &candidate))
            {
                out.push(candidate);
            }
        }

        match cur.peek() {
            Some(b',') => cur.pos += 1,
            Some(b']') => break,
            _ => {
                return Err(ShellWin32Error::InvalidState(
                    "expected ',' or ']' in apps_recent array".into(),
                ));
            }
        }
    }

    Ok(out)
}

/// Persistent MRU store of up to [`MAX_APPS_LAUNCHER_RECENTS`] (6) recently launched applications
/// backed by `%APPDATA%\rune-mac-shell\apps_recent.json` (written strictly on launch, zero polling).
#[derive(Debug, Clone)]
pub struct AppsRecentStore {
    path: PathBuf,
    items: Vec<AppsRecentRecord>,
}

impl AppsRecentStore {
    /// Returns the default `%APPDATA%\rune-mac-shell\apps_recent.json` storage path.
    pub fn default_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(
            PathBuf::from(appdata)
                .join("rune-mac-shell")
                .join("apps_recent.json"),
        )
    }

    /// Loads recently launched Apps Launcher items from `%APPDATA%\rune-mac-shell\apps_recent.json`.
    pub fn load_or_empty() -> Self {
        let path = Self::default_path()
            .unwrap_or_else(|| PathBuf::from("rune-mac-shell-apps-recent.json"));
        Self::load_or_empty_at(path)
    }

    /// Loads recently launched items from `path`, or starts empty with zero disk writes.
    pub fn load_or_empty_at(path: PathBuf) -> Self {
        if path.exists()
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(items) = decode_apps_recent_json(&text)
        {
            return Self { path, items };
        }
        Self {
            path,
            items: Vec::new(),
        }
    }

    /// Atomically persists the recent launcher list to disk.
    pub fn save(&self) -> Result<()> {
        atomic_write_json_file(
            &self.path,
            &encode_apps_recent_json(&self.items),
            "apps_recent.json",
        )
    }

    /// Prepends `record` to MRU index 0, deduplicating by identity, capping at 6 entries, and
    /// atomically persisting strictly on change (rolls back memory on disk error).
    pub fn record_launch(&mut self, mut record: AppsRecentRecord) -> Result<bool> {
        record.id = record.id.trim().to_string();
        if record.id.is_empty() {
            return Ok(false);
        }
        let prev = self.items.clone();
        self.items
            .retain(|existing| !apps_recent_same_identity(existing, &record));
        self.items.insert(0, record);
        self.items.truncate(MAX_APPS_LAUNCHER_RECENTS);

        if self.items == prev {
            return Ok(false);
        }
        if let Err(err) = self.save() {
            self.items = prev;
            return Err(err);
        }
        Ok(true)
    }

    /// Removes an entry by case-insensitive `id` and atomically persists if removed.
    pub fn remove(&mut self, id: &str) -> Result<bool> {
        let target = normalize_app_id(id);
        if target.is_empty() {
            return Ok(false);
        }
        let prev = self.items.clone();
        self.items.retain(|r| normalize_app_id(&r.id) != target);
        if self.items.len() == prev.len() {
            return Ok(false);
        }
        if let Err(err) = self.save() {
            self.items = prev;
            return Err(err);
        }
        Ok(true)
    }

    /// Clears all entries and atomically persists if non-empty.
    pub fn clear(&mut self) -> Result<bool> {
        if self.items.is_empty() {
            return Ok(false);
        }
        let prev = std::mem::take(&mut self.items);
        if let Err(err) = self.save() {
            self.items = prev;
            return Err(err);
        }
        Ok(true)
    }

    /// Returns the MRU-ordered slice of recently launched apps (`len() <= 6`).
    pub fn items(&self) -> &[AppsRecentRecord] {
        &self.items
    }

    /// Returns the backing JSON file path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}
