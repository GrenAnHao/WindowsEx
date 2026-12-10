//! Notification-to-application matching and activation planning helpers.

use std::path::Path;

use shell_ui::is_virtual_apps_launcher_id;
use shell_win32::{DockAppEntry, SpotlightEntry, TrayIconEntry};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::IsIconic;

fn strip_attribution_prefix(attribution: &str) -> &str {
    let trimmed = attribution.trim();
    for prefix in [
        "通过 ",
        "通过",
        "来自 ",
        "来自",
        "透過 ",
        "透過",
        "來自 ",
        "來自",
        "via ",
        "from ",
        "by ",
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim();
        }
        if trimmed.len() >= prefix.len()
            && trimmed
                .get(..prefix.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        {
            return trimmed[prefix.len()..].trim();
        }
    }
    trimmed
}

fn extract_aumid_tail_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Strip path prefix if `raw` is a file path (`C:\...\Antigravity.exe`)
    if let Some(stem) = Path::new(trimmed)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|_| trimmed.contains('\\') || trimmed.contains('/'))
    {
        return Some(stem.to_ascii_lowercase());
    }
    // For `PackageFamilyName!App` or `com.squirrel.App.App`, extract the most descriptive token.
    let before_bang = trimmed.split('!').next().unwrap_or(trimmed);
    let before_pkg = before_bang.split('_').next().unwrap_or(before_bang);
    let last_seg = before_pkg
        .rsplit('.')
        .find(|seg| {
            let l = seg.to_ascii_lowercase();
            !l.is_empty() && l != "app" && l != "stable" && l != "exe"
        })
        .unwrap_or(before_pkg);
    let clean = last_seg.trim().to_ascii_lowercase();
    (clean.len() >= 2).then_some(clean)
}

fn score_notification_app_match(
    item: &crate::os_services::SystemNotificationItem,
    candidate_id: &str,
    candidate_aumid: Option<&str>,
    candidate_title: &str,
    candidate_exe_stem: Option<&str>,
) -> u8 {
    let app_id = item.app_id.trim();
    let parent_id = item.parent_id.as_deref().map(str::trim).unwrap_or("");
    let app_name = item.app_name.trim();
    let attr_app = strip_attribution_prefix(&item.attribution);

    if !app_id.is_empty()
        && (candidate_id.eq_ignore_ascii_case(app_id)
            || candidate_aumid.is_some_and(|a| a.eq_ignore_ascii_case(app_id)))
    {
        return 100;
    }
    if !parent_id.is_empty()
        && (candidate_id.eq_ignore_ascii_case(parent_id)
            || candidate_aumid.is_some_and(|a| a.eq_ignore_ascii_case(parent_id)))
    {
        return 95;
    }

    let cand_title_low = candidate_title.trim().to_ascii_lowercase();
    let cand_stem_low = candidate_exe_stem
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let compact = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
            .collect()
    };
    let cand_stem_compact = compact(&cand_stem_low);

    if !app_name.is_empty() {
        let name_low = app_name.to_ascii_lowercase();
        let name_compact = compact(&name_low);
        if cand_title_low == name_low
            || (!cand_stem_low.is_empty()
                && (cand_stem_low == name_low || cand_stem_compact == name_compact))
        {
            return 90;
        }
    }

    if let Some(tail) = extract_aumid_tail_token(app_id) {
        let tail_compact = compact(&tail);
        if cand_title_low == tail
            || (!cand_stem_low.is_empty()
                && (cand_stem_low == tail || cand_stem_compact == tail_compact))
        {
            return 85;
        }
    }

    if !attr_app.is_empty() {
        let attr_low = attr_app.to_ascii_lowercase();
        if cand_title_low == attr_low
            || (attr_low.contains("edge") && cand_stem_low == "msedge")
            || (attr_low.contains("chrome") && cand_stem_low == "chrome")
            || (attr_low.contains("firefox") && cand_stem_low == "firefox")
        {
            return 80;
        }
    }

    if let Some(tail) = extract_aumid_tail_token(parent_id)
        && ((tail.contains("edge") && cand_stem_low == "msedge")
            || (!cand_stem_low.is_empty() && cand_stem_low == tail)
            || cand_title_low == tail)
    {
        return 75;
    }

    // Soft containment for names like `Qoder CN` vs `Qoder` (only when >= 4 chars).
    if !app_name.is_empty() && !cand_title_low.is_empty() {
        let name_low = app_name.to_ascii_lowercase();
        if (name_low.len() >= 4 && cand_title_low.contains(&name_low))
            || (cand_title_low.len() >= 4 && name_low.contains(&cand_title_low))
        {
            return 60;
        }
    }
    0
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::state) enum NotificationActivatePlan {
    FocusRunningWindow {
        hwnd: isize,
        deep_link_packaged: bool,
    },
    WakeRunningTray(TrayIconEntry),
    OpenSystemSettingsUri(String),
    DismissOnlyNotRunning,
}

fn match_running_dock_entry_for_notification<'a>(
    item: &crate::os_services::SystemNotificationItem,
    dock_entries: &'a [DockAppEntry],
) -> Option<&'a DockAppEntry> {
    let mut best: Option<(u8, &'a DockAppEntry)> = None;
    for entry in dock_entries {
        if is_virtual_apps_launcher_id(&entry.app_id)
            || !entry.is_running
            || !entry.hwnds.iter().any(|&h| h != 0)
        {
            continue;
        }
        let stem = entry
            .exe_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str());
        let score = score_notification_app_match(item, &entry.app_id, None, &entry.title, stem);
        if score > 0 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, entry));
        }
    }
    best.map(|(_, e)| e)
}

fn match_running_tray_entry_for_notification<'a>(
    item: &crate::os_services::SystemNotificationItem,
    tray_entries: &'a [TrayIconEntry],
) -> Option<&'a TrayIconEntry> {
    let mut best: Option<(u8, &'a TrayIconEntry)> = None;
    for entry in tray_entries {
        if entry.hwnd == 0 {
            continue;
        }
        let stem = Path::new(&entry.exe_name)
            .file_stem()
            .and_then(|s| s.to_str());
        let score = score_notification_app_match(item, &entry.id, None, &entry.tooltip, stem);
        if score > 0 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, entry));
        }
    }
    best.map(|(_, e)| e)
}

/// Computes the exact activation plan for clicking a notification card without ever cold-spawning
/// a brand-new process for an application that is not currently running.
pub(in crate::state) fn plan_notification_activation(
    item: &crate::os_services::SystemNotificationItem,
    dock_entries: &[DockAppEntry],
    tray_entries: &[TrayIconEntry],
) -> NotificationActivatePlan {
    let launch = item.launch_arg.trim();
    let is_ms_settings = launch.len() > "ms-settings:".len()
        && launch
            .get(.."ms-settings:".len())
            .is_some_and(|p| p.eq_ignore_ascii_case("ms-settings:"));

    if let Some(running_dock) = match_running_dock_entry_for_notification(item, dock_entries)
        && let Some(hwnd) = running_dock
            .hwnds
            .iter()
            .copied()
            .find(|&h| h != 0 && !unsafe { IsIconic(HWND(h as *mut _)) }.as_bool())
            .or_else(|| running_dock.hwnds.iter().copied().find(|&h| h != 0))
    {
        let is_packaged_immersive = item.app_id.contains('!')
            || item.parent_id.as_deref().is_some_and(|p| p.contains('!'));
        let has_protocol_or_payload = !launch.is_empty()
            && (item.activation_type.eq_ignore_ascii_case("protocol")
                || crate::os_services::looks_like_activation_uri(launch)
                || is_packaged_immersive);
        return NotificationActivatePlan::FocusRunningWindow {
            hwnd,
            deep_link_packaged: is_packaged_immersive && has_protocol_or_payload,
        };
    }

    if let Some(running_tray) = match_running_tray_entry_for_notification(item, tray_entries) {
        return NotificationActivatePlan::WakeRunningTray(running_tray.clone());
    }

    if is_ms_settings {
        return NotificationActivatePlan::OpenSystemSettingsUri(launch.to_string());
    }

    NotificationActivatePlan::DismissOnlyNotRunning
}

pub(in crate::state) fn match_dock_entry_for_notification<'a>(
    item: &crate::os_services::SystemNotificationItem,
    dock_entries: &'a [DockAppEntry],
) -> Option<&'a DockAppEntry> {
    let mut best: Option<(u8, &'a DockAppEntry)> = None;
    for entry in dock_entries {
        if is_virtual_apps_launcher_id(&entry.app_id) {
            continue;
        }
        let stem = entry
            .exe_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str());
        let mut score = score_notification_app_match(item, &entry.app_id, None, &entry.title, stem);
        if score == 0 {
            continue;
        }
        // Prefer running entries with live windows on ties.
        if !entry.hwnds.is_empty() {
            score = score.saturating_add(2);
        }
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, entry));
        }
    }
    best.map(|(_, e)| e)
}

pub(super) fn match_catalog_entry_for_notification<'a>(
    item: &crate::os_services::SystemNotificationItem,
    catalog: &'a [SpotlightEntry],
) -> Option<&'a SpotlightEntry> {
    let mut best: Option<(u8, &'a SpotlightEntry)> = None;
    for entry in catalog {
        let stem = entry
            .launch_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str());
        let score = score_notification_app_match(
            item,
            &entry.id,
            entry.aumid.as_deref(),
            &entry.title,
            stem,
        );
        if score > 0 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, entry));
        }
    }
    best.map(|(_, e)| e)
}
