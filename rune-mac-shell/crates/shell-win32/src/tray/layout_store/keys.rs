use std::collections::HashSet;
use std::fmt;

use super::super::types::{
    TRAY_LAYOUT_SCHEMA_VERSION, TrayIconEntry, TrayRuntimeKey, normalized_exe_key_from_str,
    normalized_guid_string,
};

// ---------------------------------------------------------------------------
// Stable Key (`TrayStableKey`) & Dual-Zone Layout Types
// ---------------------------------------------------------------------------

/// Cross-reboot stable identifier for a system tray icon.
///
/// Format precedence:
/// 1. Normalized GUID (`"guid:<lowercase-hyphenated>"`) when a valid non-zero GUID is present;
/// 2. `lowercase(resolved_exe_path) + "#" + uID` (e.g. `c:\program files\app\app.exe#1`);
/// 3. Fallback `"id:<lower-id>"` or `"uid:<uid>"` if neither GUID nor executable path is available.
///
/// For single-tray-icon processes whose `uID` changes dynamically across restarts,
/// [`TrayStableKey::exe_fallback_key`] extracts `lowercase(resolved_exe_path)` so persisted zone
/// and ordering are preserved seamlessly.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrayStableKey(String);

impl TrayStableKey {
    /// Builds the canonical [`TrayStableKey`] for a live [`TrayIconEntry`].
    pub fn from_entry(entry: &TrayIconEntry) -> Self {
        Self::from_parts(
            entry.guid.as_deref(),
            &entry.exe_name,
            entry.uid,
            Some(&entry.id),
        )
    }

    /// Builds a canonical [`TrayStableKey`] from optional GUID, executable path, `uID`, and
    /// optional fallback ID string.
    pub fn from_parts(
        guid: Option<&str>,
        exe_path: &str,
        uid: u32,
        fallback_id: Option<&str>,
    ) -> Self {
        if let Some(norm_guid) = normalized_guid_string(guid) {
            return Self(format!("guid:{norm_guid}"));
        }
        let norm_exe = normalized_exe_key_from_str(exe_path);
        if !norm_exe.is_empty() {
            return Self(format!("{norm_exe}#{uid}"));
        }
        if let Some(fid) = fallback_id {
            let trimmed = fid.trim();
            if let Some(after) = trimmed
                .strip_prefix("guid:")
                .or_else(|| trimmed.strip_prefix("GUID:"))
                && let Some(norm_guid) = normalized_guid_string(Some(after))
            {
                return Self(format!("guid:{norm_guid}"));
            }
            if !trimmed.is_empty() {
                return Self(format!("id:{}", trimmed.to_ascii_lowercase()));
            }
        }
        Self(format!("uid:{uid}"))
    }

    /// Normalizes a persisted key string from `tray_layout.json` into canonical form.
    pub fn normalize_raw(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Self(String::new());
        }
        if let Some(after) = trimmed
            .strip_prefix("guid:")
            .or_else(|| trimmed.strip_prefix("GUID:"))
        {
            if let Some(norm_guid) = normalized_guid_string(Some(after)) {
                return Self(format!("guid:{norm_guid}"));
            }
            return Self(format!(
                "guid:{}",
                after.trim().trim_matches(['{', '}']).to_ascii_lowercase()
            ));
        }
        if let Some(norm_guid) = normalized_guid_string(Some(trimmed)) {
            return Self(format!("guid:{norm_guid}"));
        }
        if let Some(after) = trimmed
            .strip_prefix("id:")
            .or_else(|| trimmed.strip_prefix("ID:"))
        {
            return Self(format!("id:{}", after.trim().to_ascii_lowercase()));
        }
        if let Some(after) = trimmed
            .strip_prefix("uid:")
            .or_else(|| trimmed.strip_prefix("UID:"))
        {
            return Self(format!("uid:{}", after.trim()));
        }
        if let Some((prefix, suffix)) = trimmed.rsplit_once('#')
            && !suffix.is_empty()
            && suffix.bytes().all(|b| b.is_ascii_digit())
            && let Ok(uid) = suffix.parse::<u32>()
        {
            let norm_exe = normalized_exe_key_from_str(prefix);
            if !norm_exe.is_empty() {
                return Self(format!("{norm_exe}#{uid}"));
            }
        }
        let norm_exe = normalized_exe_key_from_str(trimmed);
        if !norm_exe.is_empty() {
            Self(norm_exe)
        } else {
            Self(trimmed.to_ascii_lowercase())
        }
    }

    /// Returns the canonical string slice representation.
    #[inline]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes this key and returns its underlying canonical `String`.
    #[inline]
    pub fn into_string(self) -> String {
        self.0
    }

    /// Returns `true` if this key is backed by a normalized GUID.
    #[inline]
    pub fn is_guid(&self) -> bool {
        self.0.starts_with("guid:")
    }

    /// Returns the `lowercase(exe_path)` fallback key when this key is executable-backed
    /// (`"<exe>#<uid>"` or bare `"<exe>"`), or `None` for GUID/id/uid-only keys.
    pub fn exe_fallback_key(&self) -> Option<&str> {
        if self.0.is_empty()
            || self.0.starts_with("guid:")
            || self.0.starts_with("id:")
            || self.0.starts_with("uid:")
        {
            return None;
        }
        if let Some((prefix, suffix)) = self.0.rsplit_once('#')
            && !prefix.is_empty()
            && !suffix.is_empty()
            && suffix.bytes().all(|b| b.is_ascii_digit())
            && suffix.parse::<u32>().is_ok()
        {
            return Some(prefix);
        }
        Some(self.0.as_str())
    }

    /// Returns `true` when this key matches `entry` either exactly or (for single-tray-icon
    /// processes with dynamic `uID`) via `lowercase(exe_path)`.
    pub fn matches_entry(&self, entry: &TrayIconEntry, single_icon_process: bool) -> bool {
        let entry_key = Self::from_entry(entry);
        if self == &entry_key {
            return true;
        }
        if single_icon_process
            && let Some(key_exe) = self.exe_fallback_key()
        {
            let entry_exe = normalized_exe_key_from_str(&entry.exe_name);
            if !entry_exe.is_empty() && key_exe == entry_exe {
                return true;
            }
        }
        false
    }
}

impl fmt::Display for TrayStableKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for TrayStableKey {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<String> for TrayStableKey {
    fn from(value: String) -> Self {
        Self::normalize_raw(&value)
    }
}

impl TrayIconEntry {
    /// Computes the cross-reboot [`TrayStableKey`] for this tray icon.
    pub fn stable_key(&self) -> TrayStableKey {
        TrayStableKey::from_entry(self)
    }

    /// Runtime slot key `(normalized_owner_hwnd, uid)`.
    #[inline]
    pub const fn runtime_key(&self) -> TrayRuntimeKey {
        (self.hwnd, self.uid)
    }

    /// Deterministic non-zero 64-bit runtime slot ID derived from `(hwnd, uid)` when `hwnd != 0`,
    /// falling back to `id` when `hwnd == 0` (unbound `NotifyIconSettings` entries).
    #[inline]
    pub fn runtime_id(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        if self.hwnd != 0 {
            for b in (self.hwnd as u64).to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            for b in self.uid.to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        } else {
            for &b in self.id.as_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        if h == 0 { 1 } else { h }
    }
}

/// Dual-zone MenuBar tray partition: `[ › ] [ Collapsible ] │ [ Pinned ]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayZone {
    Collapsible,
    Pinned,
}

/// Persisted dual-zone tray ordering and expansion state stored in
/// `%APPDATA%\rune-mac-shell\tray_layout.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayLayoutConfig {
    pub schema_version: u32,
    pub pinned_keys: Vec<String>,
    pub collapsible_keys: Vec<String>,
    pub is_expanded: bool,
}

impl Default for TrayLayoutConfig {
    fn default() -> Self {
        Self {
            schema_version: TRAY_LAYOUT_SCHEMA_VERSION,
            pinned_keys: Vec::new(),
            collapsible_keys: Vec::new(),
            is_expanded: false,
        }
    }
}

impl TrayLayoutConfig {
    /// Normalizes all persisted keys, deduplicates within each zone, and resolves any cross-zone
    /// duplicate deterministically in favor of `pinned_keys`.
    pub fn normalized(mut self) -> Self {
        if self.schema_version == 0 {
            self.schema_version = TRAY_LAYOUT_SCHEMA_VERSION;
        }
        let mut seen = HashSet::new();
        let mut pinned = Vec::with_capacity(self.pinned_keys.len());
        for raw in self.pinned_keys {
            let norm = TrayStableKey::normalize_raw(&raw).into_string();
            if !norm.is_empty() && seen.insert(norm.clone()) {
                pinned.push(norm);
            }
        }
        let mut collapsible = Vec::with_capacity(self.collapsible_keys.len());
        for raw in self.collapsible_keys {
            let norm = TrayStableKey::normalize_raw(&raw).into_string();
            if !norm.is_empty() && seen.insert(norm.clone()) {
                collapsible.push(norm);
            }
        }
        self.pinned_keys = pinned;
        self.collapsible_keys = collapsible;
        self
    }
}

/// Ordered dual-zone output produced by [`super::partition_tray_icons`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayLayoutPartition {
    /// Left-hand collapsible tray icons (`is_promoted == false`), ordered left-to-right.
    pub collapsible: Vec<TrayIconEntry>,
    /// Right-hand pinned tray icons (`is_promoted == true`), ordered left-to-right.
    pub pinned: Vec<TrayIconEntry>,
    /// Persisted expansion preference copied from [`TrayLayoutConfig::is_expanded`].
    pub is_expanded: bool,
}

impl TrayLayoutPartition {
    /// Returns a flattened icon list in UI order (`collapsible` first, `pinned` last).
    pub fn into_ordered_entries(mut self) -> Vec<TrayIconEntry> {
        self.collapsible.extend(self.pinned);
        self.collapsible
    }

    /// Clones a flattened icon list in UI order (`collapsible` first, `pinned` last).
    pub fn ordered_entries(&self) -> Vec<TrayIconEntry> {
        let mut out = Vec::with_capacity(self.collapsible.len() + self.pinned.len());
        out.extend(self.collapsible.iter().cloned());
        out.extend(self.pinned.iter().cloned());
        out
    }
}

/// Outcome of applying a drag reorder or cross-divider zone switch via [`super::apply_tray_drag_reorder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayDragCommitResult {
    pub config: TrayLayoutConfig,
    pub moved_key: TrayStableKey,
    pub from_zone: TrayZone,
    pub to_zone: TrayZone,
    pub crossed_divider: bool,
    pub changed: bool,
}
