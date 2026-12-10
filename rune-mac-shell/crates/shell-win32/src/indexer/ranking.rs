use crate::window_tracker::{RunningWindowInfo, SystemLocale};

use super::calculator::evaluate_calculator;
use super::categories::{AppCategory, SpotlightEntry, SpotlightItemKind, classify_app_category};
use super::commands::{builtin_commands_for_locale, score_builtin_command_query};
use super::fuzzy::{extract_pinyin_initials, fuzzy_score, is_cjk_ideograph};

fn kind_priority(kind: SpotlightItemKind) -> u8 {
    match kind {
        SpotlightItemKind::Calculator => 4,
        SpotlightItemKind::OpenWindow => 3,
        SpotlightItemKind::Application => 2,
        SpotlightItemKind::Command => 1,
    }
}

#[cfg(test)]
pub(super) fn rank_spotlight_results_localized(
    query: &str,
    indexed_apps: &[SpotlightEntry],
    open_windows: &[RunningWindowInfo],
    max_results: usize,
    is_zh: bool,
) -> Vec<SpotlightEntry> {
    let locale = if is_zh {
        SystemLocale::ZhCn
    } else {
        SystemLocale::EnUs
    };
    rank_spotlight_results_for_locale(query, indexed_apps, open_windows, max_results, locale)
}

#[cfg(test)]
pub(super) fn rank_spotlight_results(
    query: &str,
    indexed_apps: &[SpotlightEntry],
    open_windows: &[RunningWindowInfo],
    max_results: usize,
) -> Vec<SpotlightEntry> {
    rank_spotlight_results_for_locale(
        query,
        indexed_apps,
        open_windows,
        max_results,
        SystemLocale::EnUs,
    )
}

pub(super) fn sort_apps_for_display(apps: &mut [SpotlightEntry]) {
    apps.sort_by(|a, b| {
        let key_a = display_sort_key(&a.title);
        let key_b = display_sort_key(&b.title);
        key_a.cmp(&key_b).then_with(|| a.id.cmp(&b.id))
    });
}

fn display_sort_key(title: &str) -> (u8, String, String) {
    let trimmed = title.trim();
    let lower = trimmed.to_lowercase();
    let first_is_cjk = trimmed.chars().next().is_some_and(is_cjk_ideograph);
    if first_is_cjk {
        let pinyin: String = extract_pinyin_initials(trimmed).into_iter().collect();
        (1, pinyin, lower)
    } else {
        (0, lower.clone(), lower)
    }
}

/// Pure in-memory filter & ranker over indexed [`SpotlightEntry`] applications supporting
/// [`AppCategory`] filtering, substring, fuzzy subsequence, and Chinese Pinyin initial matching.
pub fn filter_and_rank_apps(
    indexed_apps: &[SpotlightEntry],
    query: &str,
    category: AppCategory,
    _is_zh: bool,
) -> Vec<SpotlightEntry> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        let mut filtered: Vec<SpotlightEntry> = indexed_apps
            .iter()
            .filter(|app| category == AppCategory::All || app.category == category)
            .cloned()
            .collect();
        sort_apps_for_display(&mut filtered);
        return filtered;
    }

    let mut scored: Vec<(i32, SpotlightEntry)> = Vec::new();
    for app in indexed_apps {
        if category != AppCategory::All && app.category != category {
            continue;
        }
        let title_score = fuzzy_score(trimmed, &app.title);
        let sub_score = fuzzy_score(trimmed, &app.subtitle).map(|s| s - 120);
        if let Some(best) = title_score.into_iter().chain(sub_score).max() {
            scored.push((best, app.clone()));
        }
    }
    scored.sort_by(|(sa, a), (sb, b)| {
        sb.cmp(sa)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    scored.into_iter().map(|(_, app)| app).collect()
}

pub(super) fn rank_spotlight_results_for_locale(
    query: &str,
    indexed_apps: &[SpotlightEntry],
    open_windows: &[RunningWindowInfo],
    max_results: usize,
    locale: SystemLocale,
) -> Vec<SpotlightEntry> {
    let trimmed = query.trim();
    let mut results: Vec<(i32, SpotlightEntry)> = Vec::new();
    let open_win_prefix = match locale {
        SystemLocale::ZhCn => "已打开窗口",
        SystemLocale::ZhTw | SystemLocale::ZhHk => "已開啟視窗",
        SystemLocale::EnUs => "Open Window",
    };
    let calc_prefix = match locale {
        SystemLocale::ZhCn => "计算器",
        SystemLocale::ZhTw => "計算機",
        SystemLocale::ZhHk => "計數機",
        SystemLocale::EnUs => "Calculator",
    };

    if trimmed.is_empty() {
        // Empty query: show active/open windows first, followed by built-in commands.
        for w in open_windows.iter().take(max_results) {
            let title = if !w.title.is_empty() {
                w.title.clone()
            } else {
                w.app_name.clone()
            };
            results.push((
                100,
                SpotlightEntry {
                    id: format!("win:{:#x}", w.hwnd),
                    title,
                    subtitle: format!("{open_win_prefix} — {}", w.app_name),
                    kind: SpotlightItemKind::OpenWindow,
                    category: classify_app_category(None, &w.app_name, w.exe_path.as_deref()),
                    launch_path: w.exe_path.clone(),
                    hwnd: Some(w.hwnd),
                    command_id: None,
                    icon_path: w.exe_path.clone(),
                    aumid: w.window_aumid.clone().or_else(|| w.process_aumid.clone()),
                },
            ));
        }
        for cmd in builtin_commands_for_locale(locale) {
            if results.len() >= max_results {
                break;
            }
            results.push((50, cmd));
        }
        results.truncate(max_results);
        return results.into_iter().map(|(_, e)| e).collect();
    }

    // 1. Live Calculator result always floats to the top
    if let Some(calc_val) = evaluate_calculator(trimmed) {
        results.push((
            10_000,
            SpotlightEntry {
                id: "calc:result".into(),
                title: format!("= {calc_val}"),
                subtitle: format!("{calc_prefix} — {trimmed}"),
                kind: SpotlightItemKind::Calculator,
                category: AppCategory::Utilities,
                launch_path: None,
                hwnd: None,
                command_id: Some(calc_val),
                icon_path: None,
                aumid: None,
            },
        ));
    }

    // 2. Open Windows
    for w in open_windows {
        let title_score = fuzzy_score(trimmed, &w.title);
        let app_score = fuzzy_score(trimmed, &w.app_name).map(|s| s + 15);
        if let Some(best) = title_score.into_iter().chain(app_score).max() {
            let display_title = if !w.title.is_empty() {
                w.title.clone()
            } else {
                w.app_name.clone()
            };
            results.push((
                best + 40,
                SpotlightEntry {
                    id: format!("win:{:#x}", w.hwnd),
                    title: display_title,
                    subtitle: format!("{open_win_prefix} — {}", w.app_name),
                    kind: SpotlightItemKind::OpenWindow,
                    category: classify_app_category(None, &w.app_name, w.exe_path.as_deref()),
                    launch_path: w.exe_path.clone(),
                    hwnd: Some(w.hwnd),
                    command_id: None,
                    icon_path: w.exe_path.clone(),
                    aumid: w.window_aumid.clone().or_else(|| w.process_aumid.clone()),
                },
            ));
        }
    }

    // 3. Indexed Applications
    for app in indexed_apps {
        let title_score = fuzzy_score(trimmed, &app.title);
        let sub_score = fuzzy_score(trimmed, &app.subtitle).map(|s| s - 120);
        if let Some(best) = title_score.into_iter().chain(sub_score).max() {
            results.push((best, app.clone()));
        }
    }

    // 4. Built-in Commands (multilingual Chinese + English alias matching)
    for cmd in builtin_commands_for_locale(locale) {
        if let Some(best) = score_builtin_command_query(trimmed, &cmd) {
            results.push((best + 10, cmd));
        }
    }

    results.sort_by(|(sa, a), (sb, b)| {
        sb.cmp(sa)
            .then_with(|| kind_priority(b.kind).cmp(&kind_priority(a.kind)))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    results.truncate(max_results);
    results.into_iter().map(|(_, e)| e).collect()
}
