use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, SHGetPathFromIDListW, ShellLink};
use windows::core::{HSTRING, Interface};

use crate::icons::{expand_env_strings, normalize_shell_parsing_path, parse_url_shortcut_fields};
use crate::raii::OwnedCoTaskMemPtr;
use crate::window_tracker::{extract_squirrel_process_start_arg, normalize_path_key};
use crate::{ComGuard, PKEY_APP_USER_MODEL_ID, utf16_slice_to_string};

use super::categories::{AppCategory, SpotlightEntry, SpotlightItemKind, classify_app_category};
use super::filter::{
    canonical_target_key, is_blacklisted_title_or_target, is_supported_launch_url,
    normalize_launch_url_key, normalize_shortcut_arguments,
};
use super::roots::{AppScanRoot, ScanRootKind};

pub(super) fn run_background_shortcut_scan(
    roots: &[AppScanRoot],
    launcher_roots: &[AppScanRoot],
    apps: &RwLock<Vec<SpotlightEntry>>,
    launcher_apps: &RwLock<Vec<SpotlightEntry>>,
    ready: &AtomicBool,
    scan_started: &AtomicBool,
) {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    scan_started.store(true, Ordering::Release);
    let scanned_all = scan_app_roots(roots);
    let scanned_launcher = if roots == launcher_roots {
        scanned_all.clone()
    } else {
        scan_app_roots(launcher_roots)
    };
    {
        let mut guard = apps.write().unwrap_or_else(|e| e.into_inner());
        *guard = scanned_all;
    }
    {
        let mut guard = launcher_apps.write().unwrap_or_else(|e| e.into_inner());
        *guard = scanned_launcher;
    }
    ready.store(true, Ordering::Release);
}

struct DiscoveredAppFile {
    path: PathBuf,
    kind: ScanRootKind,
}

struct ResolvedLnkMetadata {
    loaded_ok: bool,
    target_path: Option<PathBuf>,
    arguments: String,
    has_custom_icon: bool,
    aumid: Option<String>,
    points_to_dir: bool,
}

struct CandidateApp {
    dedup_key: String,
    title: String,
    subtitle: String,
    category: AppCategory,
    launch_path: PathBuf,
    icon_path: Option<PathBuf>,
    aumid: Option<String>,
    has_custom_icon: bool,
    source_kind: ScanRootKind,
}

/// Synchronously scans the provided [`AppScanRoot`] list (using STA COM for `.lnk` parsing),
/// applying Desktop Depth=1 containment, protocol/blacklist cleaning, and cross-source smart
/// deduplication (preferring Desktop display names & custom icons while preserving distinct
/// arguments like `chrome_proxy.exe --app-id=...`).
pub fn scan_app_roots(roots: &[AppScanRoot]) -> Vec<SpotlightEntry> {
    let _com = ComGuard::init_sta();
    let mut files: Vec<DiscoveredAppFile> = Vec::new();
    for root in roots {
        collect_root_candidates(root, &mut files);
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));

    let mut merged: HashMap<String, CandidateApp> = HashMap::new();
    let mut key_order: Vec<String> = Vec::new();

    for item in files {
        let path = item.path;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let title = stem.trim().to_string();
        if title.is_empty() {
            continue;
        }

        let candidate = match ext.as_str() {
            "lnk" => build_lnk_candidate(&path, &title, item.kind),
            "exe" => build_exe_candidate(&path, &title, item.kind),
            "appref-ms" => build_appref_candidate(&path, &title, item.kind),
            "url" => build_url_candidate(&path, &title, item.kind),
            _ => None,
        };

        let Some(incoming) = candidate else {
            continue;
        };

        if let Some(existing) = merged.get_mut(&incoming.dedup_key) {
            merge_duplicate_candidates(existing, incoming);
        } else {
            key_order.push(incoming.dedup_key.clone());
            merged.insert(incoming.dedup_key.clone(), incoming);
        }
    }

    let mut entries = Vec::with_capacity(key_order.len());
    for key in key_order {
        if let Some(c) = merged.remove(&key) {
            entries.push(SpotlightEntry {
                id: format!("app:{}", normalize_path_key(&c.launch_path)),
                title: c.title,
                subtitle: c.subtitle,
                kind: SpotlightItemKind::Application,
                category: c.category,
                launch_path: Some(c.launch_path.clone()),
                hwnd: None,
                command_id: None,
                icon_path: c.icon_path.or(Some(c.launch_path)),
                aumid: c.aumid,
            });
        }
    }

    entries
}

fn merge_duplicate_candidates(existing: &mut CandidateApp, incoming: CandidateApp) {
    let incoming_prio = incoming.source_kind.merge_priority();
    let existing_prio = existing.source_kind.merge_priority();

    if incoming_prio > existing_prio {
        // Incoming source has higher priority (e.g., Desktop beats Start Menu):
        // prefer Desktop display name & launch_path; keep custom icon if Desktop has one, or
        // inherit Start Menu's custom icon if Desktop had none; inherit specific category if
        // Desktop fell back to generic `Utilities`.
        let keep_existing_custom_icon = !incoming.has_custom_icon && existing.has_custom_icon;
        let inherited_icon = if keep_existing_custom_icon {
            existing.icon_path.clone()
        } else {
            incoming.icon_path.clone()
        };
        let inherited_cat = if incoming.category == AppCategory::Utilities
            && existing.category != AppCategory::Utilities
        {
            existing.category
        } else {
            incoming.category
        };
        existing.title = incoming.title;
        existing.subtitle = incoming.subtitle;
        existing.category = inherited_cat;
        existing.launch_path = incoming.launch_path;
        existing.icon_path = inherited_icon;
        if incoming.aumid.is_some() {
            existing.aumid = incoming.aumid;
        }
        existing.has_custom_icon = incoming.has_custom_icon || keep_existing_custom_icon;
        existing.source_kind = incoming.source_kind;
    } else if incoming_prio == existing_prio {
        if !existing.has_custom_icon && incoming.has_custom_icon {
            existing.icon_path = incoming.icon_path;
            existing.has_custom_icon = true;
        }
        if existing.aumid.is_none() && incoming.aumid.is_some() {
            existing.aumid = incoming.aumid;
        }
        if existing.category == AppCategory::Utilities && incoming.category != AppCategory::Utilities
        {
            existing.category = incoming.category;
        }
    } else {
        // Existing source already has higher priority (e.g., Desktop already won):
        // still inherit explicit custom icon, AUMID, or concrete category from Start Menu if Desktop lacks them.
        if !existing.has_custom_icon && incoming.has_custom_icon {
            existing.icon_path = incoming.icon_path;
            existing.has_custom_icon = true;
        }
        if existing.aumid.is_none() && incoming.aumid.is_some() {
            existing.aumid = incoming.aumid;
        }
        if existing.category == AppCategory::Utilities && incoming.category != AppCategory::Utilities
        {
            existing.category = incoming.category;
        }
    }
}

fn build_lnk_candidate(path: &Path, title: &str, kind: ScanRootKind) -> Option<CandidateApp> {
    let meta = resolve_lnk_metadata(path);
    if meta.points_to_dir {
        return None;
    }
    let norm_args = normalize_shortcut_arguments(&meta.arguments);
    if is_blacklisted_title_or_target(title, meta.target_path.as_deref(), &norm_args) {
        return None;
    }

    let dedup_key = if let Some(ref target) = meta.target_path {
        format!("target:{}|{}", canonical_target_key(target), norm_args)
    } else if let Some(ref aumid) = meta.aumid {
        format!("aumid:{}", aumid.to_ascii_lowercase())
    } else if !meta.loaded_ok {
        // Synthetic stub `.lnk` (e.g. unit tests) or unreadable link: deduplicate by title.
        format!("title:{}", title.to_lowercase())
    } else {
        format!("title:{}", title.to_lowercase())
    };

    // For Squirrel `Update.exe --processStart Foo.exe`, surface `Foo.exe` in subtitle & category.
    let display_target_name = meta.target_path.as_deref().and_then(|tp| {
        let is_update = tp
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("update.exe"));
        if is_update {
            extract_squirrel_process_start_arg(&meta.arguments)
        } else {
            tp.file_name().and_then(|n| n.to_str()).map(String::from)
        }
    });
    let subtitle = display_target_name
        .as_deref()
        .map(|name| format!("Application — {name}"))
        .unwrap_or_else(|| "Application".to_string());

    let category = classify_app_category(Some(path), title, meta.target_path.as_deref());

    // Keep the `.lnk` path itself as `icon_path` so Tier 2 in `icons.rs` always evaluates
    // `GetIconLocation` + `icon_index`, `ExpandEnvironmentStringsW`, and Squirrel `Update.exe`
    // `< 64px` wrapper penetration cleanly (and preserves custom-icon overrides across dedup).
    let icon_path = Some(path.to_path_buf());

    Some(CandidateApp {
        dedup_key,
        title: title.to_string(),
        subtitle,
        category,
        launch_path: path.to_path_buf(),
        icon_path,
        aumid: meta.aumid,
        has_custom_icon: meta.has_custom_icon,
        source_kind: kind,
    })
}

fn build_exe_candidate(path: &Path, title: &str, kind: ScanRootKind) -> Option<CandidateApp> {
    if is_blacklisted_title_or_target(title, Some(path), "") {
        return None;
    }
    let dedup_key = format!("target:{}|", canonical_target_key(path));
    let subtitle = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|name| format!("Application — {name}"))
        .unwrap_or_else(|| "Application".to_string());
    let category = classify_app_category(Some(path), title, Some(path));
    Some(CandidateApp {
        dedup_key,
        title: title.to_string(),
        subtitle,
        category,
        launch_path: path.to_path_buf(),
        icon_path: Some(path.to_path_buf()),
        aumid: None,
        has_custom_icon: false,
        source_kind: kind,
    })
}

fn build_appref_candidate(path: &Path, title: &str, kind: ScanRootKind) -> Option<CandidateApp> {
    if is_blacklisted_title_or_target(title, None, "") {
        return None;
    }
    let dedup_key = format!("appref:{}", title.to_lowercase());
    let category = classify_app_category(Some(path), title, None);
    Some(CandidateApp {
        dedup_key,
        title: title.to_string(),
        subtitle: "Application".to_string(),
        category,
        launch_path: path.to_path_buf(),
        icon_path: Some(path.to_path_buf()),
        aumid: None,
        has_custom_icon: false,
        source_kind: kind,
    })
}

fn build_url_candidate(path: &Path, title: &str, kind: ScanRootKind) -> Option<CandidateApp> {
    if is_blacklisted_title_or_target(title, None, "") {
        return None;
    }
    let fields = parse_url_shortcut_fields(path);
    let url = fields.url?;
    if !is_supported_launch_url(&url) {
        return None;
    }
    let norm_url = normalize_launch_url_key(&url);
    let dedup_key = format!("url:{norm_url}");
    let scheme_label = norm_url.split_once("://").map(|(s, _)| s).unwrap_or("app");
    let subtitle = format!("Application — {scheme_label}");
    let category = if matches!(
        scheme_label,
        "steam"
            | "com.epicgames.launcher"
            | "uplay"
            | "upc"
            | "origin"
            | "origin2"
            | "ea"
            | "electronicarts"
            | "battlenet"
            | "blizzard"
            | "goggalaxy"
            | "riotclient"
            | "xbox"
            | "ms-xbox"
            | "xboxlive"
            | "wegame"
            | "rail"
            | "hyp"
            | "hoyoverse"
            | "roblox-player"
            | "minecraft"
            | "itch"
            | "playnite"
            | "curseforge"
            | "rockstar"
            | "bethesdanet"
            | "amazon-games"
    ) {
        AppCategory::Games
    } else {
        classify_app_category(Some(path), title, None)
    };
    let has_custom_icon = fields.icon_file.as_ref().is_some_and(|p| p.exists());
    // Store `.url` itself as `icon_path` so Tier 1 in `icons.rs` parses both `IconFile` and
    // `IconIndex` (with `ExpandEnvironmentStringsW`) and decodes the largest `.ico` / 256px PNG frame.
    let icon_path = Some(path.to_path_buf());

    Some(CandidateApp {
        dedup_key,
        title: title.to_string(),
        subtitle,
        category,
        launch_path: path.to_path_buf(),
        icon_path,
        aumid: None,
        has_custom_icon,
        source_kind: kind,
    })
}

fn is_collectible_ext(path: &Path, allow_direct_exe: bool) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            e.eq_ignore_ascii_case("lnk")
                || e.eq_ignore_ascii_case("url")
                || e.eq_ignore_ascii_case("appref-ms")
                || (allow_direct_exe && e.eq_ignore_ascii_case("exe"))
        })
}

fn collect_root_candidates(root: &AppScanRoot, out: &mut Vec<DiscoveredAppFile>) {
    if root.recursive {
        collect_shortcuts_recursive(&root.path, 0, root.kind, root.is_desktop, out);
    } else {
        // Strict Depth = 1 for Desktop / PublicDesktop: NEVER descend into any subdirectory!
        let Ok(rd) = std::fs::read_dir(&root.path) else {
            return;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                continue;
            }
            let is_file = ft.is_file() || (ft.is_symlink() && path.is_file());
            if is_file && is_collectible_ext(&path, root.is_desktop) {
                out.push(DiscoveredAppFile {
                    path,
                    kind: root.kind,
                });
            }
        }
    }
}

fn collect_shortcuts_recursive(
    dir: &Path,
    depth: usize,
    kind: ScanRootKind,
    allow_direct_exe: bool,
    out: &mut Vec<DiscoveredAppFile>,
) {
    if depth > 6 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_shortcuts_recursive(&path, depth + 1, kind, allow_direct_exe, out);
        } else if ft.is_file() && is_collectible_ext(&path, allow_direct_exe) {
            out.push(DiscoveredAppFile { path, kind });
        }
    }
}

fn resolve_lnk_metadata(lnk_path: &Path) -> ResolvedLnkMetadata {
    let empty = ResolvedLnkMetadata {
        loaded_ok: false,
        target_path: None,
        arguments: String::new(),
        has_custom_icon: false,
        aumid: None,
        points_to_dir: false,
    };

    let link: IShellLinkW = match unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
    {
        Ok(l) => l,
        Err(_) => return empty,
    };
    let persist: IPersistFile = match link.cast() {
        Ok(p) => p,
        Err(_) => return empty,
    };
    let wide = HSTRING::from(normalize_shell_parsing_path(lnk_path));
    if unsafe { persist.Load(&wide, STGM_READ) }.is_err() {
        return empty;
    }

    let mut target_buf = [0u16; 1024];
    let target_path = if unsafe { link.GetPath(&mut target_buf, std::ptr::null_mut(), 0) }.is_ok() {
        let raw = utf16_slice_to_string(&target_buf);
        let expanded = expand_env_strings(&raw);
        let norm = normalize_shell_parsing_path(Path::new(&expanded));
        (!norm.is_empty()).then(|| PathBuf::from(norm))
    } else {
        None
    };

    let mut points_to_dir = target_path.as_ref().is_some_and(|p| p.is_dir());
    if !points_to_dir
        && target_path.is_none()
        && let Ok(pidl) = unsafe { link.GetIDList() }
        && let Some(pidl_guard) = OwnedCoTaskMemPtr::<ITEMIDLIST>::from_raw(pidl)
    {
        let mut id_buf = [0u16; 260];
        if unsafe { SHGetPathFromIDListW(pidl_guard.as_ptr(), &mut id_buf) }.as_bool() {
            let s = utf16_slice_to_string(&id_buf);
            let trimmed = s.trim();
            if !trimmed.is_empty() && Path::new(trimmed).is_dir() {
                points_to_dir = true;
            }
        }
    }

    let mut args_buf = [0u16; 1024];
    let arguments = if unsafe { link.GetArguments(&mut args_buf) }.is_ok() {
        utf16_slice_to_string(&args_buf).trim().to_string()
    } else {
        String::new()
    };

    let mut icon_buf = [0u16; 1024];
    let mut icon_index: i32 = 0;
    let icon_location = if unsafe { link.GetIconLocation(&mut icon_buf, &mut icon_index) }.is_ok() {
        let raw = utf16_slice_to_string(&icon_buf);
        let expanded = expand_env_strings(&raw);
        let norm = normalize_shell_parsing_path(Path::new(&expanded));
        (!norm.is_empty()).then(|| (PathBuf::from(norm), icon_index))
    } else {
        None
    };

    let has_custom_icon = match (&icon_location, &target_path) {
        (Some((ic_path, ic_idx)), Some(tp)) => {
            *ic_idx != 0
                || !normalize_path_key(ic_path).eq_ignore_ascii_case(&normalize_path_key(tp))
        }
        (Some(_), None) => true,
        (None, _) => false,
    };

    let aumid = link.cast::<IPropertyStore>().ok().and_then(|store| {
        let prop = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_ID) }.ok()?;
        let s = prop.to_string();
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    });

    ResolvedLnkMetadata {
        loaded_ok: true,
        target_path,
        arguments,
        has_custom_icon,
        aumid,
        points_to_dir,
    }
}
