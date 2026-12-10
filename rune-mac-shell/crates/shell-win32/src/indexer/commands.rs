use crate::window_tracker::SystemLocale;

use super::categories::{AppCategory, SpotlightEntry, SpotlightItemKind};
use super::fuzzy::fuzzy_score;

/// Built-in Spotlight command IDs.
pub const CMD_LOCK_SCREEN: &str = "lock_screen";
pub const CMD_SLEEP: &str = "sleep";
pub const CMD_EMPTY_RECYCLE_BIN: &str = "empty_recycle_bin";
pub const CMD_SYSTEM_SETTINGS: &str = "system_settings";
pub const CMD_TASK_MANAGER: &str = "task_manager";
pub const CMD_TOGGLE_DOCK_AUTOHIDE: &str = "toggle_dock_autohide";
pub const CMD_TOGGLE_LANGUAGE: &str = "cmd:toggle_language";
pub const CMD_QUIT_SHELL: &str = "quit_shell";

struct BuiltinCommandSpec {
    entry_id: &'static str,
    command_id: &'static str,
    title_zh: &'static str,
    subtitle_zh: &'static str,
    title_zh_tw: &'static str,
    subtitle_zh_tw: &'static str,
    title_zh_hk: &'static str,
    subtitle_zh_hk: &'static str,
    title_en: &'static str,
    subtitle_en: &'static str,
    aliases: &'static [&'static str],
}

const BUILTIN_COMMAND_SPECS: &[BuiltinCommandSpec] = &[
    BuiltinCommandSpec {
        entry_id: "cmd:lock_screen",
        command_id: CMD_LOCK_SCREEN,
        title_zh: "锁定屏幕",
        subtitle_zh: "系统命令",
        title_zh_tw: "鎖定螢幕",
        subtitle_zh_tw: "系統命令",
        title_zh_hk: "鎖定螢幕",
        subtitle_zh_hk: "系統命令",
        title_en: "Lock Screen",
        subtitle_en: "System Command",
        aliases: &["锁屏", "锁定屏幕", "锁定", "鎖屏", "鎖定螢幕", "鎖定", "lock screen", "lock"],
    },
    BuiltinCommandSpec {
        entry_id: "cmd:sleep",
        command_id: CMD_SLEEP,
        title_zh: "睡眠",
        subtitle_zh: "系统命令",
        title_zh_tw: "睡眠",
        subtitle_zh_tw: "系統命令",
        title_zh_hk: "睡眠",
        subtitle_zh_hk: "系統命令",
        title_en: "Sleep",
        subtitle_en: "System Command",
        aliases: &["睡眠", "休眠", "sleep", "suspend"],
    },
    BuiltinCommandSpec {
        entry_id: "cmd:empty_recycle_bin",
        command_id: CMD_EMPTY_RECYCLE_BIN,
        title_zh: "清空废纸篓",
        subtitle_zh: "系统命令",
        title_zh_tw: "清空垃圾桶",
        subtitle_zh_tw: "系統命令",
        title_zh_hk: "清空廢紙簍",
        subtitle_zh_hk: "系統命令",
        title_en: "Empty Recycle Bin",
        subtitle_en: "System Command",
        aliases: &[
            "清空废纸篓",
            "清空回收站",
            "废纸篓",
            "回收站",
            "清空垃圾桶",
            "清空資源回收筒",
            "垃圾桶",
            "資源回收筒",
            "清空廢紙簍",
            "廢紙簍",
            "empty trash",
            "empty recycle bin",
            "trash",
            "recycle bin",
        ],
    },
    BuiltinCommandSpec {
        entry_id: "cmd:system_settings",
        command_id: CMD_SYSTEM_SETTINGS,
        title_zh: "系统设置",
        subtitle_zh: "系统命令",
        title_zh_tw: "系統設定",
        subtitle_zh_tw: "系統命令",
        title_zh_hk: "系統設定",
        subtitle_zh_hk: "系統命令",
        title_en: "System Settings",
        subtitle_en: "System Command",
        aliases: &[
            "系统设置",
            "设置",
            "偏好设置",
            "系統設定",
            "設定",
            "偏好設定",
            "system settings",
            "settings",
            "preferences",
        ],
    },
    BuiltinCommandSpec {
        entry_id: "cmd:task_manager",
        command_id: CMD_TASK_MANAGER,
        title_zh: "任务管理器",
        subtitle_zh: "系统命令",
        title_zh_tw: "工作管理員",
        subtitle_zh_tw: "系統命令",
        title_zh_hk: "工作管理員",
        subtitle_zh_hk: "系統命令",
        title_en: "Task Manager",
        subtitle_en: "System Command",
        aliases: &[
            "任务管理器",
            "活动监视器",
            "进程管理",
            "工作管理員",
            "活動監視器",
            "處理程序管理",
            "task manager",
            "activity monitor",
            "taskmgr",
        ],
    },
    BuiltinCommandSpec {
        entry_id: "cmd:toggle_dock_autohide",
        command_id: CMD_TOGGLE_DOCK_AUTOHIDE,
        title_zh: "切换程序坞自动隐藏",
        subtitle_zh: "Rune Shell",
        title_zh_tw: "切換 Dock 自動隱藏",
        subtitle_zh_tw: "Rune Shell",
        title_zh_hk: "切換 Dock 自動隱藏",
        subtitle_zh_hk: "Rune Shell",
        title_en: "Toggle Dock Auto-Hide",
        subtitle_en: "Rune Shell",
        aliases: &[
            "自动隐藏",
            "程序坞自动隐藏",
            "切换自动隐藏",
            "隐藏程序坞",
            "自動隱藏",
            "Dock 自動隱藏",
            "切換自動隱藏",
            "隱藏 Dock",
            "toggle dock auto-hide",
            "auto-hide",
            "autohide",
            "dock auto-hide",
        ],
    },
    BuiltinCommandSpec {
        entry_id: CMD_TOGGLE_LANGUAGE,
        command_id: CMD_TOGGLE_LANGUAGE,
        title_zh: "切换语言 (中文 / English)",
        subtitle_zh: "Rune Shell",
        title_zh_tw: "切換語言 (繁體 / English)",
        subtitle_zh_tw: "Rune Shell",
        title_zh_hk: "切換語言 (繁體 / English)",
        subtitle_zh_hk: "Rune Shell",
        title_en: "Switch Language (中文 / English)",
        subtitle_en: "Rune Shell",
        aliases: &[
            "语言",
            "切换语言",
            "中文",
            "英文",
            "中英文",
            "語言",
            "切換語言",
            "繁體",
            "繁體中文",
            "正體中文",
            "香港",
            "香港繁體",
            "language",
            "toggle language",
            "switch language",
            "chinese",
            "english",
        ],
    },
    BuiltinCommandSpec {
        entry_id: "cmd:quit_shell",
        command_id: CMD_QUIT_SHELL,
        title_zh: "退出 Rune Shell",
        subtitle_zh: "Rune Shell",
        title_zh_tw: "結束 Rune Shell",
        subtitle_zh_tw: "Rune Shell",
        title_zh_hk: "結束 Rune Shell",
        subtitle_zh_hk: "Rune Shell",
        title_en: "Quit Rune Shell",
        subtitle_en: "Rune Shell",
        aliases: &[
            "退出",
            "退出 Rune Shell",
            "关闭壳层",
            "結束",
            "結束 Rune Shell",
            "關閉殼層",
            "quit rune shell",
            "quit",
            "exit",
        ],
    },
];

fn spec_to_entry(spec: &BuiltinCommandSpec, locale: SystemLocale) -> SpotlightEntry {
    let (title, subtitle) = match locale {
        SystemLocale::ZhCn => (spec.title_zh, spec.subtitle_zh),
        SystemLocale::ZhTw => (spec.title_zh_tw, spec.subtitle_zh_tw),
        SystemLocale::ZhHk => (spec.title_zh_hk, spec.subtitle_zh_hk),
        SystemLocale::EnUs => (spec.title_en, spec.subtitle_en),
    };
    SpotlightEntry {
        id: spec.entry_id.to_string(),
        title: title.to_string(),
        subtitle: subtitle.to_string(),
        kind: SpotlightItemKind::Command,
        category: AppCategory::System,
        launch_path: None,
        hwnd: None,
        command_id: Some(spec.command_id.to_string()),
        icon_path: None,
        aumid: None,
    }
}

/// Built-in system & Rune Shell commands localized to `locale`, backed by
/// Simplified Chinese, Traditional Chinese, and English search aliases in Spotlight ranking.
pub fn builtin_commands_for_locale(locale: SystemLocale) -> Vec<SpotlightEntry> {
    BUILTIN_COMMAND_SPECS
        .iter()
        .map(|spec| spec_to_entry(spec, locale))
        .collect()
}

/// Built-in system & Rune Shell commands localized to Chinese (`is_zh = true`) or English
/// (`is_zh = false`), backed by multilingual search aliases in Spotlight ranking.
pub fn builtin_commands_localized(is_zh: bool) -> Vec<SpotlightEntry> {
    let locale = if is_zh {
        SystemLocale::ZhCn
    } else {
        SystemLocale::EnUs
    };
    builtin_commands_for_locale(locale)
}

/// Built-in system & Rune Shell commands (English titles for compatibility; see
/// [`builtin_commands_for_locale`] for locale-aware display).
pub fn builtin_commands() -> Vec<SpotlightEntry> {
    builtin_commands_for_locale(SystemLocale::EnUs)
}

/// Computes the best multilingual fuzzy match score for `query` against a built-in command's
/// localized titles, command ID, and all aliases.
pub fn score_builtin_command_query(query: &str, entry: &SpotlightEntry) -> Option<i32> {
    let mut best = fuzzy_score(query, &entry.title);
    if let Some(cid) = entry.command_id.as_deref() {
        let cleaned_cid = cid.strip_prefix("cmd:").unwrap_or(cid).replace('_', " ");
        if let Some(id_score) = fuzzy_score(query, &cleaned_cid).map(|s| s - 40) {
            best = Some(best.map_or(id_score, |b| b.max(id_score)));
        }
        if let Some(spec) = BUILTIN_COMMAND_SPECS
            .iter()
            .find(|s| s.command_id == cid || s.entry_id == entry.id)
        {
            for candidate in [
                spec.title_zh,
                spec.title_zh_tw,
                spec.title_zh_hk,
                spec.title_en,
            ]
                .into_iter()
                .chain(spec.aliases.iter().copied())
            {
                if let Some(alias_score) = fuzzy_score(query, candidate) {
                    best = Some(best.map_or(alias_score, |b| b.max(alias_score)));
                }
            }
        }
    }
    best
}
