//! Windows Known Folder resolution (`FOLDERID_Downloads`) and non-hidden recent directory
//! enumeration for Dock folder stacks (`Downloads Stack`).

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

use crate::ComGuard;
use crate::raii::OwnedCoTaskMemPwstr;

/// Default and maximum number of recent entries returned for a Dock folder stack popover.
pub const DEFAULT_FOLDER_STACK_LIMIT: usize = 15;

/// Single visible file or subdirectory item returned by [`list_recent_folder_items`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderStackEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    /// Effective recency timestamp (`max(modified, created)`) in Unix epoch seconds.
    pub timestamp_unix_secs: u64,
    /// File size in bytes (`0` for directories).
    pub size_bytes: u64,
}

/// Resolves the target directory for the Dock Downloads Stack.
///
/// - When `override_path` contains a non-empty trimmed path, returns it directly (even if
///   currently unreachable so the UI can surface a graceful empty/error state + "Open in Explorer").
/// - Otherwise resolves the current user's Windows Known Folder (`FOLDERID_Downloads`) via
///   `SHGetKnownFolderPath`, falling back to `%USERPROFILE%\Downloads`.
pub fn resolve_downloads_folder(override_path: Option<&str>) -> Option<PathBuf> {
    if let Some(raw) = override_path {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }

    let _com = ComGuard::init_sta();
    if let Ok(pwstr) = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }
        && let Some(guard) = OwnedCoTaskMemPwstr::from_raw(pwstr)
    {
        let path_str = guard.to_string_lossy();
        let trimmed = path_str.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }

    std::env::var_os("USERPROFILE").map(|profile| PathBuf::from(profile).join("Downloads"))
}

fn system_time_to_unix_nanos(t: Option<SystemTime>) -> u128 {
    t.and_then(|st| st.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Enumerates visible entries in `dir`, excluding:
/// - `desktop.ini` (case-insensitive)
/// - `.`-prefixed hidden entries
/// - entries with `FILE_ATTRIBUTE_HIDDEN` or `FILE_ATTRIBUTE_SYSTEM`
///
/// Entries are sorted newest-first by `max(modified_time, created_time)` (with deterministic
/// case-insensitive filename tie-breaking) and capped at `limit.min(DEFAULT_FOLDER_STACK_LIMIT)`.
/// Returns an empty list cleanly if `dir` does not exist or cannot be read.
pub fn list_recent_folder_items(dir: &Path, limit: usize) -> Vec<FolderStackEntry> {
    let cap = limit.min(DEFAULT_FOLDER_STACK_LIMIT);
    if cap == 0 {
        return Vec::new();
    }

    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let hidden_or_system = FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0;
    let mut scored: Vec<(u128, FolderStackEntry)> = Vec::new();

    for dir_entry in read_dir.flatten() {
        let name = dir_entry.file_name().to_string_lossy().into_owned();
        if name.is_empty()
            || name.starts_with('.')
            || name.eq_ignore_ascii_case("desktop.ini")
        {
            continue;
        }

        let Ok(meta) = dir_entry.metadata() else {
            continue;
        };
        if (meta.file_attributes() & hidden_or_system) != 0 {
            continue;
        }

        let mtime_ns = system_time_to_unix_nanos(meta.modified().ok());
        let ctime_ns = system_time_to_unix_nanos(meta.created().ok());
        let effective_ns = mtime_ns.max(ctime_ns);
        let is_dir = meta.is_dir();
        let size_bytes = if is_dir { 0 } else { meta.len() };

        scored.push((
            effective_ns,
            FolderStackEntry {
                name,
                path: dir_entry.path(),
                is_dir,
                timestamp_unix_secs: (effective_ns / 1_000_000_000) as u64,
                size_bytes,
            },
        ));
    }

    scored.sort_by(|(ts_a, a), (ts_b, b)| {
        ts_b.cmp(ts_a)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    scored.truncate(cap);
    scored.into_iter().map(|(_, entry)| entry).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::FileTimes;
    use std::time::Duration;
    use windows::Win32::Storage::FileSystem::SetFileAttributesW;
    use windows::core::HSTRING;

    #[test]
    fn resolve_downloads_folder_handles_override_and_known_folder() {
        let custom = resolve_downloads_folder(Some(r"  D:\CustomDownloads  "));
        assert_eq!(custom, Some(PathBuf::from(r"D:\CustomDownloads")));

        let blank_override = resolve_downloads_folder(Some("   "));
        let known = resolve_downloads_folder(None);
        assert!(known.is_some(), "Windows FOLDERID_Downloads must resolve");
        assert_eq!(blank_override, known);
    }

    #[test]
    fn list_recent_folder_items_filters_hidden_system_dot_desktop_ini_sorts_and_caps() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "rune-mac-shell-folder-stack-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp downloads dir");

        // Excluded entries: desktop.ini, dotfile, Win32 hidden, Win32 system.
        std::fs::write(tmp_dir.join("desktop.ini"), b"[.ShellClassInfo]").expect("desktop.ini");
        std::fs::write(tmp_dir.join("DESKTOP.INI"), b"[.ShellClassInfo]").expect("DESKTOP.INI");
        std::fs::write(tmp_dir.join(".hidden_dot"), b"secret").expect(".hidden_dot");

        let hidden_path = tmp_dir.join("win_hidden.txt");
        std::fs::write(&hidden_path, b"hidden").expect("win_hidden.txt");
        let wide_hidden = HSTRING::from(hidden_path.as_os_str());
        unsafe {
            SetFileAttributesW(&wide_hidden, FILE_ATTRIBUTE_HIDDEN)
                .expect("set FILE_ATTRIBUTE_HIDDEN");
        }

        let sys_path = tmp_dir.join("win_system.sys");
        std::fs::write(&sys_path, b"system").expect("win_system.sys");
        let wide_sys = HSTRING::from(sys_path.as_os_str());
        unsafe {
            SetFileAttributesW(&wide_sys, FILE_ATTRIBUTE_SYSTEM)
                .expect("set FILE_ATTRIBUTE_SYSTEM");
        }

        // Create 18 visible files + 1 visible directory with controlled mtimes so cap(15) & order are deterministic.
        let base_time = SystemTime::now() + Duration::from_secs(60);
        for i in 0u64..18 {
            let p = tmp_dir.join(format!("item_{i:02}.txt"));
            let file = std::fs::File::create(&p).expect("create visible file");
            std::fs::write(&p, format!("payload-{i}")).expect("write visible file");
            let t = base_time + Duration::from_secs(i * 10);
            let times = FileTimes::new().set_modified(t);
            file.set_times(times).expect("set_times");
        }

        let subdir = tmp_dir.join("Z_NewestFolder");
        std::fs::create_dir_all(&subdir).expect("create subdir");
        // Put one extra file with a newer mtime than all others (except compare with folder ctime/mtime).
        let newest_file = tmp_dir.join("brand_new_archive.zip");
        let nf = std::fs::File::create(&newest_file).expect("create newest file");
        std::fs::write(&newest_file, b"0123456789").expect("write newest file");
        let newest_time = base_time + Duration::from_secs(1_000);
        nf.set_times(FileTimes::new().set_modified(newest_time))
            .expect("set newest mtime");

        // Request 25 -> must strictly cap at DEFAULT_FOLDER_STACK_LIMIT (15).
        let items = list_recent_folder_items(&tmp_dir, 25);
        assert_eq!(items.len(), DEFAULT_FOLDER_STACK_LIMIT);
        assert_eq!(items[0].name, "brand_new_archive.zip");
        assert!(!items[0].is_dir);
        assert_eq!(items[0].size_bytes, 10);
        assert_eq!(items[1].name, "item_17.txt");
        assert_eq!(items[2].name, "item_16.txt");

        // Verify none of the excluded items appear anywhere.
        for item in &items {
            assert!(!item.name.eq_ignore_ascii_case("desktop.ini"));
            assert!(!item.name.starts_with('.'));
            assert_ne!(item.name, "win_hidden.txt");
            assert_ne!(item.name, "win_system.sys");
        }

        // Verify directory detection (`is_dir == true`, `size_bytes == 0`).
        let subdir_only_dir = tmp_dir.join("OnlySubdirTest");
        std::fs::create_dir_all(subdir_only_dir.join("NestedFolder")).expect("create nested dir");
        std::fs::write(subdir_only_dir.join("readme.md"), b"hello").expect("write readme");
        let sub_items = list_recent_folder_items(&subdir_only_dir, 15);
        assert_eq!(sub_items.len(), 2);
        let dir_entry = sub_items
            .iter()
            .find(|e| e.name == "NestedFolder")
            .expect("NestedFolder present");
        assert!(dir_entry.is_dir);
        assert_eq!(dir_entry.size_bytes, 0);
        let file_entry = sub_items
            .iter()
            .find(|e| e.name == "readme.md")
            .expect("readme.md present");
        assert!(!file_entry.is_dir);
        assert_eq!(file_entry.size_bytes, 5);

        // Smaller explicit limit & unreachable folder return cleanly.
        assert_eq!(list_recent_folder_items(&tmp_dir, 3).len(), 3);
        assert!(list_recent_folder_items(&tmp_dir, 0).is_empty());
        assert!(list_recent_folder_items(&tmp_dir.join("nonexistent_dir_xyz"), 15).is_empty());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
