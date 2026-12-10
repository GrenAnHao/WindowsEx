//! Win32 shortcut & UWP/MSIX catalog deduplication and category inference.

use std::collections::HashMap;
use std::path::PathBuf;

use shell_ui::UiLocale;
use shell_win32::{AppCategory, SpotlightEntry, SpotlightItemKind};

fn infer_uwp_app_category(title: &str, subtitle: &str, aumid: Option<&str>) -> AppCategory {
    let hay = format!(
        "{} {} {}",
        title.to_ascii_lowercase(),
        subtitle.to_ascii_lowercase(),
        aumid.unwrap_or_default().to_ascii_lowercase()
    );
    if hay.contains("terminal")
        || hay.contains("powershell")
        || hay.contains("visual studio")
        || hay.contains("vscode")
        || hay.contains("dev home")
        || hay.contains("wsl")
        || hay.contains("windbg")
    {
        AppCategory::Developer
    } else if hay.contains("xbox")
        || hay.contains("solitaire")
        || hay.contains("minecraft")
        || hay.contains("game")
    {
        AppCategory::Games
    } else if hay.contains("photo")
        || hay.contains("照片")
        || hay.contains("music")
        || hay.contains("video")
        || hay.contains("media")
        || hay.contains("camera")
        || hay.contains("相机")
        || hay.contains("clipchamp")
        || hay.contains("spotify")
        || hay.contains("movies")
    {
        AppCategory::Media
    } else if hay.contains("whatsapp")
        || hay.contains("telegram")
        || hay.contains("teams")
        || hay.contains("mail")
        || hay.contains("邮件")
        || hay.contains("outlook")
        || hay.contains("skype")
        || hay.contains("phone link")
    {
        AppCategory::Social
    } else if hay.contains("settings")
        || hay.contains("设置")
        || hay.contains("store")
        || hay.contains("商店")
        || hay.contains("security")
        || hay.contains("defender")
        || hay.contains("feedback")
        || hay.contains("clock")
        || hay.contains("时钟")
        || hay.contains("calculator")
        || hay.contains("计算器")
    {
        AppCategory::System
    } else if hay.contains("word")
        || hay.contains("excel")
        || hay.contains("powerpoint")
        || hay.contains("onenote")
        || hay.contains("office")
        || hay.contains("notepad")
        || hay.contains("记事本")
        || hay.contains("to do")
        || hay.contains("sticky notes")
        || hay.contains("calendar")
        || hay.contains("日历")
    {
        AppCategory::Productivity
    } else {
        AppCategory::Utilities
    }
}

/// Merges 4-source Win32 shortcut entries (`SpotlightIndexer`) with WinRT `PackageManager`
/// UWP/MSIX entries via the 3-tier `os_services::deduplicate_app_catalog` pipeline
/// (AUMID -> normalized path/install_dir + args -> normalized display name), preserving Desktop
/// title/custom-icon priority and distinct `--app-id` shortcuts.
pub fn merge_shortcut_and_uwp_entries(
    shortcuts: Vec<SpotlightEntry>,
    uwp_apps: Vec<crate::os_services::AppLaunchEntry>,
    locale: UiLocale,
) -> Vec<SpotlightEntry> {
    if uwp_apps.is_empty() {
        return shortcuts;
    }

    let mut orig_by_id: HashMap<String, SpotlightEntry> = HashMap::with_capacity(shortcuts.len());
    let mut candidates = Vec::with_capacity(shortcuts.len());
    for entry in shortcuts {
        let is_desktop_source = entry.launch_path.as_deref().is_some_and(|p| {
            p.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()).is_some_and(|n| {
                n.eq_ignore_ascii_case("desktop")
            })
        });
        let target_exe = entry
            .launch_path
            .as_ref()
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            })
            .cloned();
        candidates.push(crate::os_services::CatalogCandidate {
            id: entry.id.clone(),
            title: entry.title.clone(),
            subtitle: entry.subtitle.clone(),
            launch_path: entry.launch_path.clone(),
            target_exe,
            arguments: None,
            aumid: entry.aumid.clone(),
            icon_path: entry.icon_path.clone(),
            is_desktop_source,
        });
        orig_by_id.insert(entry.id.clone(), entry);
    }

    let default_subtitle = locale.strings().spotlight_kind_app;
    let merged = crate::os_services::deduplicate_app_catalog(candidates, uwp_apps);
    merged
        .into_iter()
        .map(|item| {
            let orig = orig_by_id.remove(&item.id);
            let category = orig
                .as_ref()
                .map(|o| o.category)
                .unwrap_or_else(|| infer_uwp_app_category(&item.title, &item.subtitle, item.aumid.as_deref()));
            let subtitle = if !item.subtitle.trim().is_empty() {
                item.subtitle
            } else if let Some(ref o) = orig
                && !o.subtitle.trim().is_empty()
            {
                o.subtitle.clone()
            } else {
                default_subtitle.to_string()
            };
            let launch_path = item.launch_path.or_else(|| {
                item.aumid
                    .as_ref()
                    .map(|a| PathBuf::from(format!(r"shell:AppsFolder\{a}")))
            });
            SpotlightEntry {
                id: item.id,
                title: item.title,
                subtitle,
                kind: SpotlightItemKind::Application,
                category,
                launch_path,
                hwnd: orig.as_ref().and_then(|o| o.hwnd),
                command_id: orig.as_ref().and_then(|o| o.command_id.clone()),
                icon_path: item.icon_path,
                aumid: item.aumid,
            }
        })
        .collect()
}
