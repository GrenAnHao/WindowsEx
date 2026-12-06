use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::window_tracker::normalize_app_id;
use crate::{Result, ShellWin32Error};

use super::json::{JsonCursor, atomic_write_json_file, json_escape_str};

/// Serializes a case-insensitive `app_id -> icon_path` override map into deterministic UTF-8 JSON.
pub fn encode_icon_overrides_json(overrides: &HashMap<String, PathBuf>) -> String {
    let mut pairs: Vec<(&String, &PathBuf)> = overrides.iter().collect();
    pairs.sort_by_key(|(a, _)| *a);

    let mut out = String::from("{\n");
    for (idx, (k, v)) in pairs.iter().enumerate() {
        out.push_str("  ");
        json_escape_str(k, &mut out);
        out.push_str(": ");
        json_escape_str(&v.to_string_lossy(), &mut out);
        if idx + 1 < pairs.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("}\n");
    out
}

/// Parses an `app_id -> icon_path` override map from UTF-8 JSON, normalizing keys to lowercase.
pub fn decode_icon_overrides_json(input: &str) -> Result<HashMap<String, PathBuf>> {
    let mut cur = JsonCursor::new(input);
    cur.expect_byte(b'{')?;
    let mut out = HashMap::new();
    if cur.peek() == Some(b'}') {
        return Ok(out);
    }

    loop {
        let key = cur.parse_string()?;
        cur.expect_byte(b':')?;
        let val = cur.parse_optional_string()?;
        let norm_key = normalize_app_id(&key);
        if !norm_key.is_empty()
            && let Some(path_str) = val
        {
            let trimmed = path_str.trim();
            if !trimmed.is_empty() {
                out.insert(norm_key, PathBuf::from(trimmed));
            }
        }
        match cur.peek() {
            Some(b',') => cur.pos += 1,
            Some(b'}') => break,
            _ => {
                return Err(ShellWin32Error::InvalidState(
                    "expected ',' or '}' in icon overrides JSON".into(),
                ));
            }
        }
    }
    cur.expect_byte(b'}')?;
    Ok(out)
}

/// Persistent case-insensitive `app_id -> custom_icon_path` map backed by
/// `%APPDATA%\rune-mac-shell\icon_overrides.json`.
#[derive(Debug, Clone)]
pub struct IconOverrideStore {
    path: PathBuf,
    overrides: HashMap<String, PathBuf>,
}

impl IconOverrideStore {
    /// Returns the default `%APPDATA%\rune-mac-shell\icon_overrides.json` storage path.
    pub fn default_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(
            PathBuf::from(appdata)
                .join("rune-mac-shell")
                .join("icon_overrides.json"),
        )
    }

    /// Loads custom icon overrides from `%APPDATA%\rune-mac-shell\icon_overrides.json`, or starts empty.
    pub fn load_or_empty() -> Self {
        let path = Self::default_path()
            .unwrap_or_else(|| PathBuf::from("rune-mac-shell-icon-overrides.json"));
        Self::load_or_empty_at(path)
    }

    /// Loads custom icon overrides from `path`, or initializes an empty map without disk I/O.
    pub fn load_or_empty_at(path: PathBuf) -> Self {
        if path.exists()
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(overrides) = decode_icon_overrides_json(&text)
        {
            return Self { path, overrides };
        }
        Self {
            path,
            overrides: HashMap::new(),
        }
    }

    /// Atomically persists the icon override map to disk.
    pub fn save(&self) -> Result<()> {
        atomic_write_json_file(
            &self.path,
            &encode_icon_overrides_json(&self.overrides),
            "icon_overrides.json",
        )
    }

    /// Looks up a custom icon path for `app_id` (case-insensitive).
    pub fn get(&self, app_id: &str) -> Option<&Path> {
        let key = normalize_app_id(app_id);
        if key.is_empty() {
            return None;
        }
        self.overrides.get(&key).map(PathBuf::as_path)
    }

    /// Returns `true` if `app_id` (case-insensitive) has a custom icon override.
    pub fn contains(&self, app_id: &str) -> bool {
        self.get(app_id).is_some()
    }

    /// Sets or replaces the custom icon override for `app_id` (case-insensitive) and persists
    /// atomically. Returns `Ok(false)` without writing to disk if the identical override is already set.
    pub fn set_override(&mut self, app_id: &str, icon_path: impl Into<PathBuf>) -> Result<bool> {
        let key = normalize_app_id(app_id);
        let path = icon_path.into();
        if key.is_empty() || path.as_os_str().is_empty() {
            return Err(ShellWin32Error::InvalidState(
                "icon override requires non-empty app_id and path".into(),
            ));
        }
        if self.overrides.get(&key).is_some_and(|existing| existing == &path) {
            return Ok(false);
        }
        let prev = self.overrides.insert(key.clone(), path);
        if let Err(err) = self.save() {
            match prev {
                Some(old) => {
                    self.overrides.insert(key, old);
                }
                None => {
                    self.overrides.remove(&key);
                }
            }
            return Err(err);
        }
        Ok(true)
    }

    /// Removes the custom icon override for `app_id` (case-insensitive) and persists atomically.
    /// Returns `Ok(false)` without writing to disk if no override existed.
    pub fn remove_override(&mut self, app_id: &str) -> Result<bool> {
        let key = normalize_app_id(app_id);
        if key.is_empty() {
            return Ok(false);
        }
        let Some(prev) = self.overrides.remove(&key) else {
            return Ok(false);
        };
        if let Err(err) = self.save() {
            self.overrides.insert(key, prev);
            return Err(err);
        }
        Ok(true)
    }

    /// Returns the underlying normalized override map.
    pub fn entries(&self) -> &HashMap<String, PathBuf> {
        &self.overrides
    }

    /// Returns the number of stored overrides.
    pub fn len(&self) -> usize {
        self.overrides.len()
    }

    /// Returns `true` if no overrides are stored.
    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty()
    }

    /// Returns the backing JSON file path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}
