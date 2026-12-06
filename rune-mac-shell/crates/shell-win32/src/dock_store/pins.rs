use std::path::{Path, PathBuf};

use crate::window_tracker::{
    PinnedShortcut, load_pinned_taskbar_shortcuts, normalize_app_id, normalize_path_key,
};
use crate::{Result, ShellWin32Error};

use super::json::{JsonCursor, atomic_write_json_file, json_escape_str};

/// Persistent Dock pin list backed by `%APPDATA%\rune-mac-shell\dock_pins.json`.
///
/// On first run (when the JSON file does not yet exist), seeds automatically from Windows'
/// pinned taskbar shortcuts (`load_pinned_taskbar_shortcuts()`).
#[derive(Debug, Clone)]
pub struct PinStore {
    path: PathBuf,
    pins: Vec<PinnedShortcut>,
}

impl PinStore {
    /// Returns the default `%APPDATA%\rune-mac-shell\dock_pins.json` storage path.
    pub fn default_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(
            PathBuf::from(appdata)
                .join("rune-mac-shell")
                .join("dock_pins.json"),
        )
    }

    /// Loads pinned Dock apps from `%APPDATA%\rune-mac-shell\dock_pins.json`, seeding from
    /// `load_pinned_taskbar_shortcuts()` and persisting if the file does not yet exist.
    pub fn load_or_seed() -> Self {
        let path = Self::default_path()
            .unwrap_or_else(|| PathBuf::from("rune-mac-shell-dock-pins.json"));
        Self::load_or_seed_at(path, load_pinned_taskbar_shortcuts)
    }

    /// Loads from a custom `path`, or runs `seed_fn` to initialize and persist if missing.
    pub fn load_or_seed_at<F>(path: PathBuf, seed_fn: F) -> Self
    where
        F: FnOnce() -> Vec<PinnedShortcut>,
    {
        if path.exists()
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(pins) = decode_pins_json(&text)
        {
            return Self { path, pins };
        }

        let pins = seed_fn();
        let store = Self { path, pins };
        let _ = store.save();
        store
    }

    /// Atomically persists the current pin list to disk as UTF-8 JSON by writing to a sibling
    /// temp file and replacing the target via `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`.
    pub fn save(&self) -> Result<()> {
        atomic_write_json_file(&self.path, &encode_pins_json(&self.pins), "dock_pins.json")
    }

    /// Returns `true` if `app_id` (case-insensitive) is currently pinned.
    pub fn is_pinned(&self, app_id: &str) -> bool {
        let target = normalize_app_id(app_id);
        if target.is_empty() {
            return false;
        }
        self.pins.iter().any(|p| {
            normalize_app_id(&p.app_id) == target
                || p.exe_path
                    .as_deref()
                    .is_some_and(|e| normalize_path_key(e) == target)
        })
    }

    /// Pins `shortcut` if not already present and persists to disk.
    /// Returns `Ok(true)` if newly added, `Ok(false)` if already pinned.
    pub fn pin_app(&mut self, shortcut: PinnedShortcut) -> Result<bool> {
        if self.contains_shortcut(&shortcut) {
            return Ok(false);
        }

        self.pins.push(shortcut);
        self.save()?;
        Ok(true)
    }

    /// Pins `shortcut` at pinned slot `index` (clamped to the end) if not already present, e.g.
    /// when a running/recent Dock icon is dropped between two pinned icons, and atomically
    /// persists the list (rolling the in-memory insert back if the write fails).
    /// Returns `Ok(true)` if newly inserted, `Ok(false)` if already pinned (no disk I/O).
    pub fn pin_app_at(&mut self, shortcut: PinnedShortcut, index: usize) -> Result<bool> {
        if self.contains_shortcut(&shortcut) {
            return Ok(false);
        }
        let at = index.min(self.pins.len());
        self.pins.insert(at, shortcut);
        if let Err(err) = self.save() {
            self.pins.remove(at);
            return Err(err);
        }
        Ok(true)
    }

    /// Returns `true` when `shortcut` matches an existing pin by normalized `app_id` or `exe_path`
    /// (with identical Chromium-style `profile_directory`).
    fn contains_shortcut(&self, shortcut: &PinnedShortcut) -> bool {
        let norm_id = normalize_app_id(&shortcut.app_id);
        let norm_exe = shortcut.exe_path.as_deref().map(normalize_path_key);
        let norm_prof = shortcut
            .profile_directory
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase());

        self.pins.iter().any(|p| {
            let p_prof = p
                .profile_directory
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase());
            let profiles_match = p_prof == norm_prof;
            (!norm_id.is_empty() && normalize_app_id(&p.app_id) == norm_id && profiles_match)
                || (profiles_match
                    && norm_exe.as_ref().is_some_and(|ex| {
                        !ex.is_empty()
                            && p.exe_path
                                .as_deref()
                                .is_some_and(|pe| normalize_path_key(pe) == *ex)
                    }))
        })
    }

    /// Unpins `app_id` (case-insensitive) and persists to disk.
    /// Returns `Ok(true)` if an entry was removed, `Ok(false)` if not found.
    pub fn unpin_app(&mut self, app_id: &str) -> Result<bool> {
        let target = normalize_app_id(app_id);
        let before = self.pins.len();
        self.pins.retain(|p| {
            let id_match = normalize_app_id(&p.app_id) == target;
            let exe_match = p
                .exe_path
                .as_deref()
                .is_some_and(|e| normalize_path_key(e) == target);
            !(id_match || exe_match)
        });
        if self.pins.len() != before {
            self.save()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Moves the pinned shortcut at `from_idx` to `to_idx` (shifting intermediate slots so
    /// relative order of sibling pins is preserved) and atomically persists the updated list.
    ///
    /// - Returns `Ok(true)` when the slot order changed and was atomically saved to disk.
    /// - Returns `Ok(false)` without performing any disk I/O when `from_idx == to_idx` (in bounds).
    /// - Returns `Err(ShellWin32Error::InvalidState(_))` without mutating state or writing to disk
    ///   when either index is out of bounds (`>= self.pins.len()`).
    pub fn move_pin(&mut self, from_idx: usize, to_idx: usize) -> Result<bool> {
        let len = self.pins.len();
        if from_idx >= len || to_idx >= len {
            return Err(ShellWin32Error::InvalidState(format!(
                "move_pin index out of bounds: from_idx={from_idx}, to_idx={to_idx}, len={len}"
            )));
        }
        if from_idx == to_idx {
            return Ok(false);
        }
        let item = self.pins.remove(from_idx);
        self.pins.insert(to_idx, item);
        if let Err(err) = self.save() {
            let rollback = self.pins.remove(to_idx);
            self.pins.insert(from_idx, rollback);
            return Err(err);
        }
        Ok(true)
    }

    /// Returns the ordered slice of pinned shortcuts.
    pub fn pins(&self) -> &[PinnedShortcut] {
        &self.pins
    }

    /// Returns the backing JSON file path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Serializes pinned shortcuts into formatted UTF-8 JSON.
pub fn encode_pins_json(pins: &[PinnedShortcut]) -> String {
    let mut out = String::from("[\n");
    for (idx, pin) in pins.iter().enumerate() {
        out.push_str("  {\n");
        out.push_str("    \"app_id\": ");
        json_escape_str(&pin.app_id, &mut out);
        out.push_str(",\n    \"title\": ");
        json_escape_str(&pin.title, &mut out);
        out.push_str(",\n    \"exe_path\": ");
        match &pin.exe_path {
            Some(p) => json_escape_str(&p.to_string_lossy(), &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\n    \"launch_path\": ");
        json_escape_str(&pin.launch_path.to_string_lossy(), &mut out);
        if let Some(ref prof) = pin.profile_directory {
            out.push_str(",\n    \"profile_directory\": ");
            json_escape_str(prof, &mut out);
        }
        out.push_str("\n  }");
        if idx + 1 < pins.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("]\n");
    out
}

/// Parses pinned shortcuts from UTF-8 JSON produced by [`encode_pins_json`].
pub fn decode_pins_json(input: &str) -> Result<Vec<PinnedShortcut>> {
    let mut cur = JsonCursor::new(input);
    cur.expect_byte(b'[')?;
    let mut out = Vec::new();
    if cur.peek() == Some(b']') {
        return Ok(out);
    }

    loop {
        cur.expect_byte(b'{')?;
        let mut app_id = String::new();
        let mut title = String::new();
        let mut exe_path: Option<PathBuf> = None;
        let mut launch_path: Option<PathBuf> = None;
        let mut profile_directory: Option<String> = None;

        if cur.peek() != Some(b'}') {
            loop {
                let key = cur.parse_string()?;
                cur.expect_byte(b':')?;
                match key.as_str() {
                    "app_id" => app_id = cur.parse_string()?,
                    "title" => title = cur.parse_string()?,
                    "exe_path" => exe_path = cur.parse_optional_string()?.map(PathBuf::from),
                    "launch_path" => {
                        launch_path = cur.parse_optional_string()?.map(PathBuf::from);
                    }
                    "profile_directory" => profile_directory = cur.parse_optional_string()?,
                    _ => cur.skip_unknown_value()?,
                }
                match cur.peek() {
                    Some(b',') => cur.pos += 1,
                    Some(b'}') => break,
                    _ => {
                        return Err(ShellWin32Error::InvalidState(
                            "expected ',' or '}' in pin object".into(),
                        ));
                    }
                }
            }
        }
        cur.expect_byte(b'}')?;

        if let Some(lp) = launch_path {
            out.push(PinnedShortcut {
                app_id,
                title,
                exe_path,
                launch_path: lp,
                profile_directory,
            });
        }

        match cur.peek() {
            Some(b',') => cur.pos += 1,
            Some(b']') => break,
            _ => {
                return Err(ShellWin32Error::InvalidState(
                    "expected ',' or ']' in pin array".into(),
                ));
            }
        }
    }

    Ok(out)
}
