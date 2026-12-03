//! Spotlight Application Indexer, Fuzzy Search Scorer, Safe Recursive-Descent Calculator,
//! and Win32 Unicode Clipboard Writer.

use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::Globalization::{CP_ACP, WideCharToMultiByte};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop,
    IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, SHGetPathFromIDListW, ShellLink,
};
use windows::core::{GUID, HSTRING, Interface};

use crate::icons::{expand_env_strings, normalize_shell_parsing_path, parse_url_shortcut_fields};
use crate::raii::{OwnedCoTaskMemPtr, OwnedCoTaskMemPwstr, OwnedHGlobal};
use crate::window_tracker::{
    DockAppEntry, RunningWindowInfo, detect_system_locale_is_zh,
    extract_squirrel_process_start_arg, normalize_path_key,
};
use crate::{
    ComGuard, PKEY_APP_USER_MODEL_ID, Result, ShellWin32Error, is_process_shutting_down,
    utf16_slice_to_string,
};

/// Built-in Spotlight command IDs.
pub const CMD_LOCK_SCREEN: &str = "lock_screen";
pub const CMD_SLEEP: &str = "sleep";
pub const CMD_EMPTY_RECYCLE_BIN: &str = "empty_recycle_bin";
pub const CMD_SYSTEM_SETTINGS: &str = "system_settings";
pub const CMD_TASK_MANAGER: &str = "task_manager";
pub const CMD_TOGGLE_DOCK_AUTOHIDE: &str = "toggle_dock_autohide";
pub const CMD_TOGGLE_LANGUAGE: &str = "cmd:toggle_language";
pub const CMD_QUIT_SHELL: &str = "quit_shell";

/// Category of a Spotlight search result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotlightItemKind {
    Application,
    OpenWindow,
    Command,
    Calculator,
}

/// Deterministic application category used by the Dock Apps Launcher (`rune:apps`), classified
/// once during [`SpotlightIndexer`] scanning from Start Menu subfolders and app keywords with
/// zero additional disk traversal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AppCategory {
    #[default]
    All,
    Productivity,
    Utilities,
    Developer,
    Media,
    Social,
    Games,
    System,
}

impl AppCategory {
    /// Ordered list of all filter categories (wildcard `All` followed by 7 concrete categories).
    pub const ALL_CATEGORIES: &'static [Self] = &[
        Self::All,
        Self::Productivity,
        Self::Utilities,
        Self::Developer,
        Self::Media,
        Self::Social,
        Self::Games,
        Self::System,
    ];
}

/// Classifies an application deterministically from its optional Start Menu shortcut path
/// subfolder segments, display title, and target executable path into one of the 7 concrete
/// [`AppCategory`] variants (never returns [`AppCategory::All`]).
pub fn classify_app_category(
    shortcut_path: Option<&Path>,
    title: &str,
    target_exe: Option<&Path>,
) -> AppCategory {
    let mut tokens = String::with_capacity(128);
    if !title.is_empty() {
        tokens.push_str(&title.to_lowercase());
        tokens.push(' ');
    }
    if let Some(exe) = target_exe {
        if let Some(fname) = exe.file_name().and_then(|n| n.to_str()) {
            tokens.push_str(&fname.to_ascii_lowercase());
            tokens.push(' ');
        }
        if let Some(parent) = exe.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
            let p_low = parent.to_ascii_lowercase();
            if !matches!(
                p_low.as_str(),
                "bin" | "app" | "application" | "system32" | "syswow64" | "windows" | "programs"
            ) {
                tokens.push_str(&p_low);
                tokens.push(' ');
            }
        }
    }
    if let Some(sp) = shortcut_path {
        for anc in sp.ancestors().skip(1).take(3) {
            let Some(seg) = anc.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let s_low = seg.to_lowercase();
            if matches!(
                s_low.as_str(),
                "programs"
                    | "start menu"
                    | "desktop"
                    | "windows"
                    | "microsoft"
                    | "appdata"
                    | "roaming"
                    | "programdata"
                    | "public"
            ) {
                break;
            }
            tokens.push_str(&s_low);
            tokens.push(' ');
        }
    }

    let has_any = |needles: &[&str]| needles.iter().any(|n| tokens.contains(n));

    if has_any(&[
        "visual studio",
        "vscode",
        "code.exe",
        "cursor",
        "antigravity",
        "windsurf",
        "intellij",
        "pycharm",
        "webstorm",
        "clion",
        "goland",
        "rider",
        "datagrip",
        "jetbrains",
        "android studio",
        "github",
        "git bash",
        "git gui",
        "git ",
        "docker",
        "postman",
        "insomnia",
        "wireshark",
        "fiddler",
        "putty",
        "mobaxterm",
        "xshell",
        "navicat",
        "dbeaver",
        "sublime",
        "neovim",
        "python",
        "node.js",
        "cmake",
        "mingw",
        "cygwin",
        "wsl",
        "terminal",
        "powershell",
        "pwsh",
        "cmd.exe",
        "developer",
        "development",
        "sdk",
        "开发",
    ]) {
        return AppCategory::Developer;
    }

    if has_any(&[
        "steam",
        "epic games",
        "ubisoft",
        "ea app",
        "origin",
        "battle.net",
        "blizzard",
        "gog galaxy",
        "riot",
        "league of legends",
        "valorant",
        "genshin",
        "honkai",
        "minecraft",
        "xbox",
        "wegame",
        "hoyoverse",
        "razer",
        "gaming",
        "games",
        "game",
        "游戏",
    ]) {
        return AppCategory::Games;
    }

    if has_any(&[
        "wechat",
        "weixin",
        "微信",
        "qq.exe",
        "qq ",
        " qq",
        "tim.exe",
        "discord",
        "slack",
        "telegram",
        "whatsapp",
        "signal",
        "teams",
        "zoom",
        "feishu",
        "lark",
        "飞书",
        "dingtalk",
        "钉钉",
        "skype",
        "thunderbird",
        "outlook",
        "mail",
        "邮件",
        "社交",
        "聊天",
    ]) {
        return AppCategory::Social;
    }

    if has_any(&[
        "spotify",
        "vlc",
        "potplayer",
        "mpv",
        "foobar",
        "itunes",
        "apple music",
        "netease",
        "cloudmusic",
        "网易云",
        "qq音乐",
        "qqmusic",
        "sodamusic",
        "汽水音乐",
        "bilibili",
        "哔哩哔哩",
        "obs",
        "premiere",
        "after effects",
        "photoshop",
        "illustrator",
        "lightroom",
        "davinci",
        "blender",
        "figma",
        "audacity",
        "gimp",
        "krita",
        "paint",
        "photos",
        "movies",
        "video",
        "music",
        "audio",
        "media",
        "camera",
        "剪映",
        "capcut",
        "影音",
        "视频",
        "音乐",
        "媒体",
    ]) {
        return AppCategory::Media;
    }

    if has_any(&[
        "word",
        "excel",
        "powerpoint",
        "onenote",
        "office",
        "wps",
        "libreoffice",
        "notion",
        "obsidian",
        "typora",
        "logseq",
        "evernote",
        "todo",
        "calendar",
        "acrobat",
        "foxit",
        "pdf",
        "chrome",
        "msedge",
        "edge",
        "firefox",
        "brave",
        "arc.exe",
        "opera",
        "vivaldi",
        "browser",
        "浏览器",
        "文档",
        "办公",
        "笔记",
        "日历",
    ]) {
        return AppCategory::Productivity;
    }

    if has_any(&[
        "settings",
        "control panel",
        "task manager",
        "taskmgr",
        "regedit",
        "registry",
        "services",
        "event viewer",
        "device manager",
        "disk management",
        "resource monitor",
        "performance monitor",
        "windows security",
        "defender",
        "administrative tools",
        "windows tools",
        "system tools",
        "系统",
        "控制面板",
        "任务管理器",
        "设置",
        "管理工具",
    ]) {
        return AppCategory::System;
    }

    AppCategory::Utilities
}

/// Ranked Spotlight search entry returned to `shell-ui` / `shell-app`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotlightEntry {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub kind: SpotlightItemKind,
    pub category: AppCategory,
    pub launch_path: Option<PathBuf>,
    pub hwnd: Option<isize>,
    pub command_id: Option<String>,
    pub icon_path: Option<PathBuf>,
    pub aumid: Option<String>,
}

struct BuiltinCommandSpec {
    entry_id: &'static str,
    command_id: &'static str,
    title_zh: &'static str,
    subtitle_zh: &'static str,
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
        title_en: "Lock Screen",
        subtitle_en: "System Command",
        aliases: &["锁屏", "锁定屏幕", "锁定", "lock screen", "lock"],
    },
    BuiltinCommandSpec {
        entry_id: "cmd:sleep",
        command_id: CMD_SLEEP,
        title_zh: "睡眠",
        subtitle_zh: "系统命令",
        title_en: "Sleep",
        subtitle_en: "System Command",
        aliases: &["睡眠", "休眠", "sleep", "suspend"],
    },
    BuiltinCommandSpec {
        entry_id: "cmd:empty_recycle_bin",
        command_id: CMD_EMPTY_RECYCLE_BIN,
        title_zh: "清空废纸篓",
        subtitle_zh: "系统命令",
        title_en: "Empty Recycle Bin",
        subtitle_en: "System Command",
        aliases: &[
            "清空废纸篓",
            "清空回收站",
            "废纸篓",
            "回收站",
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
        title_en: "System Settings",
        subtitle_en: "System Command",
        aliases: &[
            "系统设置",
            "设置",
            "偏好设置",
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
        title_en: "Task Manager",
        subtitle_en: "System Command",
        aliases: &[
            "任务管理器",
            "活动监视器",
            "进程管理",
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
        title_en: "Toggle Dock Auto-Hide",
        subtitle_en: "Rune Shell",
        aliases: &[
            "自动隐藏",
            "程序坞自动隐藏",
            "切换自动隐藏",
            "隐藏程序坞",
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
        title_en: "Switch Language (English / 中文)",
        subtitle_en: "Rune Shell",
        aliases: &[
            "语言",
            "切换语言",
            "中文",
            "英文",
            "中英文",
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
        title_en: "Quit Rune Shell",
        subtitle_en: "Rune Shell",
        aliases: &[
            "退出",
            "退出 Rune Shell",
            "关闭壳层",
            "quit rune shell",
            "quit",
            "exit",
        ],
    },
];

fn spec_to_entry(spec: &BuiltinCommandSpec, is_zh: bool) -> SpotlightEntry {
    SpotlightEntry {
        id: spec.entry_id.to_string(),
        title: if is_zh {
            spec.title_zh.to_string()
        } else {
            spec.title_en.to_string()
        },
        subtitle: if is_zh {
            spec.subtitle_zh.to_string()
        } else {
            spec.subtitle_en.to_string()
        },
        kind: SpotlightItemKind::Command,
        category: AppCategory::System,
        launch_path: None,
        hwnd: None,
        command_id: Some(spec.command_id.to_string()),
        icon_path: None,
        aumid: None,
    }
}

/// Built-in system & Rune Shell commands localized to Chinese (`is_zh = true`) or English
/// (`is_zh = false`), backed by bilingual search aliases in Spotlight ranking.
pub fn builtin_commands_localized(is_zh: bool) -> Vec<SpotlightEntry> {
    BUILTIN_COMMAND_SPECS
        .iter()
        .map(|spec| spec_to_entry(spec, is_zh))
        .collect()
}

/// Built-in system & Rune Shell commands (English titles for compatibility; see
/// [`builtin_commands_localized`] for locale-aware display).
pub fn builtin_commands() -> Vec<SpotlightEntry> {
    builtin_commands_localized(false)
}

/// Computes the best bilingual fuzzy match score for `query` against a built-in command's
/// Chinese title, English title, command ID, and all bilingual aliases.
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
            for candidate in std::iter::once(spec.title_zh)
                .chain(std::iter::once(spec.title_en))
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

// ---------------------------------------------------------------------------
// Fuzzy Scoring (`fuzzy_score`)
// ---------------------------------------------------------------------------

/// Case-insensitive fuzzy scorer combining exact, prefix, word-boundary substring,
/// word-initial acronym (e.g. `"vsc"` -> `"Visual Studio Code"`), and subsequence matching.
///
/// Higher scores indicate stronger matches; returns `None` when `query` does not match.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q_trimmed = query.trim();
    if q_trimmed.is_empty() {
        return (!candidate.trim().is_empty()).then_some(0);
    }
    let c_trimmed = candidate.trim();
    if c_trimmed.is_empty() {
        return None;
    }

    let q_lower = q_trimmed.to_lowercase();
    let c_lower = c_trimmed.to_lowercase();

    // 1. Exact match
    if q_lower == c_lower {
        return Some(1200);
    }

    // 2. Prefix match
    if c_lower.starts_with(&q_lower) {
        let len_penalty = (c_lower.chars().count().saturating_sub(q_lower.chars().count())) as i32;
        return Some(1000 - (len_penalty * 2).min(200));
    }

    // 3. Substring match (higher bonus if starting at a word boundary)
    if let Some(byte_idx) = c_lower.find(&q_lower) {
        let char_idx = c_lower[..byte_idx].chars().count();
        let at_word_boundary = char_idx == 0
            || c_lower[..byte_idx]
                .chars()
                .next_back()
                .is_some_and(is_word_separator);
        let base = if at_word_boundary { 860 } else { 720 };
        let pos_penalty = (char_idx as i32 * 4).min(160);
        let len_penalty = (c_lower.chars().count() as i32).min(80);
        return Some(base - pos_penalty - len_penalty);
    }

    // 4. Word-initial acronym match (e.g. "vsc" -> "Visual Studio Code", "erb" -> "Empty Recycle Bin")
    let q_chars: Vec<char> = q_lower.chars().filter(|c| !c.is_whitespace()).collect();
    if q_chars.is_empty() {
        return Some(0);
    }

    let initials: Vec<char> = extract_word_initials(c_trimmed);
    if initials.len() >= q_chars.len()
        && let Some(gap) = ordered_subsequence_gap(&q_chars, &initials)
    {
        let exact_acronym_bonus = if initials.len() == q_chars.len() { 80 } else { 0 };
        return Some(780 + exact_acronym_bonus - (gap as i32 * 12).min(150));
    }

    // 4b. Chinese Pinyin initial acronym match (e.g. "wx" -> "微信", "jsq" -> "计算器", "qqyy" -> "QQ音乐")
    if q_chars.iter().all(|c| c.is_ascii_alphabetic())
        && c_trimmed.chars().any(is_cjk_ideograph)
    {
        let py_initials: Vec<char> = extract_pinyin_initials(c_trimmed);
        if py_initials.len() >= q_chars.len() {
            let py_str: String = py_initials.iter().collect();
            if py_str == q_lower {
                return Some(960);
            }
            if py_str.starts_with(&q_lower) {
                let len_penalty = (py_initials.len() - q_chars.len()) as i32 * 4;
                return Some((920 - len_penalty).max(760));
            }
            if let Some(gap) = ordered_subsequence_gap(&q_chars, &py_initials) {
                return Some((820 - (gap as i32 * 12).min(150)).max(600));
            }
        }
    }

    // 5. Ordered fuzzy subsequence across candidate characters
    let c_chars: Vec<char> = c_lower.chars().collect();
    let mut qi = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut score: i32 = 420;

    for (ci, &ch) in c_chars.iter().enumerate() {
        if qi < q_chars.len() && ch == q_chars[qi] {
            if ci == 0 || is_word_separator(c_chars[ci - 1]) {
                score += 24;
            }
            if let Some(prev) = prev_match {
                if ci == prev + 1 {
                    score += 18;
                } else {
                    score -= ((ci - prev - 1) as i32 * 3).min(45);
                }
            } else {
                score -= (ci as i32 * 2).min(40);
            }
            prev_match = Some(ci);
            qi += 1;
        }
    }

    if qi == q_chars.len() {
        let len_penalty = (c_chars.len() as i32).min(60);
        Some((score - len_penalty).max(1))
    } else {
        None
    }
}

fn is_word_separator(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '-' | '_' | '.' | '/' | '\\' | '(' | ')' | ':')
}

fn extract_word_initials(text: &str) -> Vec<char> {
    let mut out = Vec::new();
    let mut prev_sep = true;
    let mut prev_lower = false;
    for ch in text.chars() {
        if is_word_separator(ch) {
            prev_sep = true;
            prev_lower = false;
            continue;
        }
        // Capture start of word OR CamelCase humps (e.g. "OneDrive" -> ['o', 'd']).
        if prev_sep || (prev_lower && ch.is_uppercase()) {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        }
        prev_sep = false;
        prev_lower = ch.is_lowercase();
    }
    out
}

fn ordered_subsequence_gap(needle: &[char], haystack: &[char]) -> Option<usize> {
    let mut ni = 0usize;
    let mut total_gap = 0usize;
    let mut last_idx: Option<usize> = None;
    for (hi, &ch) in haystack.iter().enumerate() {
        if ni < needle.len() && ch == needle[ni] {
            if let Some(prev) = last_idx {
                total_gap += hi - prev - 1;
            } else {
                total_gap += hi;
            }
            last_idx = Some(hi);
            ni += 1;
        }
    }
    (ni == needle.len()).then_some(total_gap)
}

#[inline]
fn is_cjk_ideograph(ch: char) -> bool {
    matches!(ch as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
}

/// Extracts Pinyin initial letters for Chinese ideographs combined with ASCII word/CamelCase initials
/// (e.g. `"微信"` -> `['w','x']`, `"QQ音乐"` -> `['q','q','y','y']`, `"计算器"` -> `['j','s','q']`).
pub fn extract_pinyin_initials(text: &str) -> Vec<char> {
    let mut out = Vec::new();
    let mut prev_sep = true;
    let mut prev_lower = false;
    let mut prev_cjk: Option<char> = None;
    for ch in text.chars() {
        if is_word_separator(ch) {
            prev_sep = true;
            prev_lower = false;
            prev_cjk = None;
            continue;
        }
        if is_cjk_ideograph(ch) {
            let contextual = if ch == '乐'
                && matches!(prev_cjk, Some('音' | '民' | '交' | '声' | '弦' | '管' | '雅' | '礼'))
            {
                Some('y')
            } else {
                cjk_pinyin_initial(ch)
            };
            if let Some(init) = contextual {
                out.push(init);
            }
            prev_sep = true;
            prev_lower = false;
            prev_cjk = Some(ch);
            continue;
        }
        if prev_sep || (prev_lower && ch.is_uppercase()) {
            for lc in ch.to_lowercase() {
                if lc.is_ascii_alphanumeric() {
                    out.push(lc);
                }
            }
        }
        prev_sep = false;
        prev_lower = ch.is_lowercase();
        prev_cjk = None;
    }
    out
}

fn cjk_pinyin_initial(ch: char) -> Option<char> {
    // Common Level-2 / polyphonic Windows app name characters not strictly inside GB2312 Level-1
    // primary phonetic order.
    match ch {
        '讯' | '迅' => return Some('x'),
        '哔' => return Some('b'),
        '哩' | '联' | '浏' => return Some('l'),
        '酷' | '夸' => return Some('k'),
        '搜' => return Some('s'),
        '剪' => return Some('j'),
        '钉' | '度' => return Some('d'),
        '飞' => return Some('f'),
        '腾' => return Some('t'),
        '网' | '微' => return Some('w'),
        '易' | '映' => return Some('y'),
        _ => {}
    }

    // Encode single UTF-16 code unit via Windows ANSI/GBK (code page 936; fall back to CP_ACP
    // only on non-PRC code pages, explicitly passing 936 first so GB2312 boundaries always apply).
    let mut u16_buf = [0u16; 2];
    let u16_slice = ch.encode_utf16(&mut u16_buf);
    let mut gbk_buf = [0u8; 4];
    let mut used_default = windows::core::BOOL::default();
    let written = unsafe {
        WideCharToMultiByte(
            936,
            0,
            u16_slice,
            Some(&mut gbk_buf),
            None,
            Some(&mut used_default),
        )
    };
    let written = if written == 0 {
        unsafe { WideCharToMultiByte(CP_ACP, 0, u16_slice, Some(&mut gbk_buf), None, None) }
    } else {
        written
    };
    if written < 2 || used_default.as_bool() {
        return None;
    }
    let code = u16::from_be_bytes([gbk_buf[0], gbk_buf[1]]);
    const GB2312_BOUNDARIES: &[(u16, char)] = &[
        (0xB0A1, 'a'),
        (0xB0C5, 'b'),
        (0xB2C1, 'c'),
        (0xB4EE, 'd'),
        (0xB6EA, 'e'),
        (0xB7A2, 'f'),
        (0xB8C1, 'g'),
        (0xB9FE, 'h'),
        (0xBBF7, 'j'),
        (0xBFA6, 'k'),
        (0xC0AC, 'l'),
        (0xC2E8, 'm'),
        (0xC4C3, 'n'),
        (0xC5B6, 'o'),
        (0xC5BE, 'p'),
        (0xC6DA, 'q'),
        (0xC8BB, 'r'),
        (0xC8F6, 's'),
        (0xCBF0, 't'),
        (0xCDDA, 'w'),
        (0xCEF4, 'x'),
        (0xD1B9, 'y'),
        (0xD4D1, 'z'),
    ];
    if !(0xB0A1..=0xD7F9).contains(&code) {
        return None;
    }
    let mut found = None;
    for &(start, letter) in GB2312_BOUNDARIES {
        if code >= start {
            found = Some(letter);
        } else {
            break;
        }
    }
    found
}

// ---------------------------------------------------------------------------
// Safe Recursive-Descent Calculator (`evaluate_calculator`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token {
    Number(f64),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
}

fn tokenize_calc(input: &str) -> Option<Vec<Token>> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut tokens = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'+' => {
                tokens.push(Token::Plus);
                i += 1;
            }
            b'-' => {
                tokens.push(Token::Minus);
                i += 1;
            }
            b'*' => {
                tokens.push(Token::Star);
                i += 1;
            }
            b'/' => {
                tokens.push(Token::Slash);
                i += 1;
            }
            b'%' => {
                tokens.push(Token::Percent);
                i += 1;
            }
            b'^' => {
                tokens.push(Token::Caret);
                i += 1;
            }
            b'(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            b'0'..=b'9' | b'.' => {
                let start = i;
                let mut seen_dot = false;
                let mut seen_digit = false;
                while i < bytes.len() {
                    match bytes[i] {
                        b'0'..=b'9' => {
                            seen_digit = true;
                            i += 1;
                        }
                        b'.' if !seen_dot => {
                            seen_dot = true;
                            i += 1;
                        }
                        _ => break,
                    }
                }
                if !seen_digit {
                    return None;
                }
                let num: f64 = input[start..i].parse().ok()?;
                if !num.is_finite() {
                    return None;
                }
                tokens.push(Token::Number(num));
            }
            _ => return None,
        }
    }

    (!tokens.is_empty()).then_some(tokens)
}

struct CalcParser<'a> {
    tokens: &'a [Token],
    pos: usize,
    depth: usize,
    has_binary_op: bool,
}

impl<'a> CalcParser<'a> {
    const MAX_DEPTH: usize = 64;

    fn peek(&self) -> Option<Token> {
        self.tokens.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut lhs = self.parse_term()?;
        while let Some(op) = self.peek() {
            match op {
                Token::Plus => {
                    self.pos += 1;
                    self.has_binary_op = true;
                    lhs += self.parse_term()?;
                }
                Token::Minus => {
                    self.pos += 1;
                    self.has_binary_op = true;
                    lhs -= self.parse_term()?;
                }
                _ => break,
            }
            if !lhs.is_finite() {
                return None;
            }
        }
        Some(lhs)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut lhs = self.parse_unary()?;
        while let Some(op) = self.peek() {
            match op {
                Token::Star => {
                    self.pos += 1;
                    self.has_binary_op = true;
                    lhs *= self.parse_unary()?;
                }
                Token::Slash => {
                    self.pos += 1;
                    self.has_binary_op = true;
                    let rhs = self.parse_unary()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs /= rhs;
                }
                Token::Percent => {
                    self.pos += 1;
                    self.has_binary_op = true;
                    let rhs = self.parse_unary()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs %= rhs;
                }
                _ => break,
            }
            if !lhs.is_finite() {
                return None;
            }
        }
        Some(lhs)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        if self.depth >= Self::MAX_DEPTH {
            return None;
        }
        match self.peek() {
            Some(Token::Plus) => {
                self.pos += 1;
                self.depth += 1;
                let v = self.parse_unary()?;
                self.depth -= 1;
                Some(v)
            }
            Some(Token::Minus) => {
                self.pos += 1;
                self.depth += 1;
                let v = self.parse_unary()?;
                self.depth -= 1;
                Some(-v)
            }
            _ => self.parse_power(),
        }
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_primary()?;
        if self.peek() == Some(Token::Caret) {
            self.pos += 1;
            self.has_binary_op = true;
            if self.depth >= Self::MAX_DEPTH {
                return None;
            }
            self.depth += 1;
            let exp = self.parse_unary()?;
            self.depth -= 1;
            let res = base.powf(exp);
            if !res.is_finite() {
                return None;
            }
            Some(res)
        } else {
            Some(base)
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        match self.peek()? {
            Token::Number(n) => {
                self.pos += 1;
                Some(n)
            }
            Token::LParen => {
                if self.depth >= Self::MAX_DEPTH {
                    return None;
                }
                self.pos += 1;
                self.depth += 1;
                let val = self.parse_expr()?;
                self.depth -= 1;
                if self.peek() != Some(Token::RParen) {
                    return None;
                }
                self.pos += 1;
                Some(val)
            }
            _ => None,
        }
    }
}

/// Evaluates a safe arithmetic expression (`+ - * / % ^`, unary `-`, parentheses, decimals)
/// and formats the result cleanly (e.g. `"128 * 4.5"` -> `Some("576")`).
///
/// Requires at least one binary operator so plain numbers like `"2026"` don't trigger noise.
pub fn evaluate_calculator(expr: &str) -> Option<String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return None;
    }
    let tokens = tokenize_calc(trimmed)?;
    let mut parser = CalcParser {
        tokens: &tokens,
        pos: 0,
        depth: 0,
        has_binary_op: false,
    };
    let mut value = parser.parse_expr()?;
    if parser.pos != tokens.len() || !parser.has_binary_op || !value.is_finite() {
        return None;
    }

    if value.abs() < 1e-12 {
        value = 0.0;
    }

    let rounded = value.round();
    if (value - rounded).abs() < 1e-9 && rounded.abs() < 9e15 {
        Some(format!("{}", rounded as i64))
    } else {
        let formatted = format!("{value:.8}");
        let trimmed_zeros = formatted.trim_end_matches('0').trim_end_matches('.');
        Some(trimmed_zeros.to_string())
    }
}

// ---------------------------------------------------------------------------
// Background Application Indexer (`SpotlightIndexer`)
// ---------------------------------------------------------------------------

/// Recommended default delay (`350 ms`, strictly `>= 300 ms`) after Dock Frame 0 before
/// [`SpotlightIndexer`] begins scanning `%ProgramData%\Microsoft\Windows\Start Menu\Programs`
/// and resolving `.lnk` shortcuts on a low-priority background thread.
pub const DEFAULT_SPOTLIGHT_SCAN_DELAY_MS: u64 = 350;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeferredScanSignal {
    Waiting,
    WakeNow,
    Cancelled,
}

/// Origin classification of an application scan root (Start Menu Programs vs. Desktop).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScanRootKind {
    CommonPrograms,
    UserPrograms,
    UserDesktop,
    PublicDesktop,
}

impl ScanRootKind {
    /// Merge priority during cross-source deduplication (Desktop takes precedence over Start Menu).
    #[inline]
    pub const fn merge_priority(self) -> u8 {
        match self {
            Self::UserDesktop => 4,
            Self::PublicDesktop => 3,
            Self::UserPrograms => 2,
            Self::CommonPrograms => 1,
        }
    }

    #[inline]
    pub const fn is_desktop(self) -> bool {
        matches!(self, Self::UserDesktop | Self::PublicDesktop)
    }
}

/// Configured directory source scanned by [`SpotlightIndexer`] and Apps Launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppScanRoot {
    pub path: PathBuf,
    pub kind: ScanRootKind,
    /// `true` for Start Menu Programs (recursive up to depth 6), `false` for Desktop (strict Depth = 1).
    pub recursive: bool,
    /// `true` for Desktop directories (permits top-level green `.exe` apps & gets dedup priority).
    pub is_desktop: bool,
}

impl AppScanRoot {
    pub fn common_programs(path: PathBuf) -> Self {
        Self {
            path,
            kind: ScanRootKind::CommonPrograms,
            recursive: true,
            is_desktop: false,
        }
    }

    pub fn user_programs(path: PathBuf) -> Self {
        Self {
            path,
            kind: ScanRootKind::UserPrograms,
            recursive: true,
            is_desktop: false,
        }
    }

    pub fn user_desktop(path: PathBuf) -> Self {
        Self {
            path,
            kind: ScanRootKind::UserDesktop,
            recursive: false,
            is_desktop: true,
        }
    }

    pub fn public_desktop(path: PathBuf) -> Self {
        Self {
            path,
            kind: ScanRootKind::PublicDesktop,
            recursive: false,
            is_desktop: true,
        }
    }

    /// Infers an [`AppScanRoot`] from a bare directory path (used by legacy `Vec<PathBuf>` constructors).
    fn infer_from_path(path: PathBuf) -> Self {
        let norm_lower = normalize_path_key(&path);
        if let Some(ud) = resolve_known_folder_path(&FOLDERID_Desktop)
            && normalize_path_key(&ud) == norm_lower
        {
            return Self::user_desktop(path);
        }
        if let Some(pd) = resolve_known_folder_path(&FOLDERID_PublicDesktop)
            && normalize_path_key(&pd) == norm_lower
        {
            return Self::public_desktop(path);
        }
        let leaf = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if leaf == "desktop" || leaf == "public_desktop" || leaf == "user_desktop" || leaf == "桌面"
        {
            if leaf.contains("public") {
                Self::public_desktop(path)
            } else {
                Self::user_desktop(path)
            }
        } else if leaf.contains("user") || norm_lower.contains("\\appdata\\") {
            Self::user_programs(path)
        } else {
            Self::common_programs(path)
        }
    }
}

fn resolve_known_folder_path(folder_id: &GUID) -> Option<PathBuf> {
    let _com = ComGuard::init_sta();
    let pwstr = unsafe { SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None) }.ok()?;
    let guard = OwnedCoTaskMemPwstr::from_raw(pwstr)?;
    let s = guard.to_string_lossy();
    let trimmed = s.trim();
    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
}

/// Background indexer scanning all 4 Windows Known Folder application sources (Common Programs,
/// User Programs, User Desktop Depth=1, Public Desktop Depth=1) resolved dynamically via
/// `SHGetKnownFolderPath`, with blacklist cleaning and cross-source smart deduplication.
///
/// For zero-I/O cold startup, construct via [`Self::new_deferred`] and call
/// [`Self::trigger_scan_after`] with `Duration::from_millis(DEFAULT_SPOTLIGHT_SCAN_DELAY_MS)`
/// strictly after Dock Frame 0 is presented.
#[derive(Clone)]
pub struct SpotlightIndexer {
    roots: Arc<Vec<AppScanRoot>>,
    launcher_roots: Arc<Vec<AppScanRoot>>,
    apps: Arc<RwLock<Vec<SpotlightEntry>>>,
    launcher_apps: Arc<RwLock<Vec<SpotlightEntry>>>,
    ready: Arc<AtomicBool>,
    scan_scheduled: Arc<AtomicBool>,
    scan_started: Arc<AtomicBool>,
    deferred_signal: Arc<(Mutex<DeferredScanSignal>, Condvar)>,
    locale_is_zh: Arc<AtomicBool>,
}

impl SpotlightIndexer {
    /// Returns the canonical machine-wide Start Menu Programs directory
    /// (`FOLDERID_CommonPrograms`, falling back to `%ProgramData%\Microsoft\Windows\Start Menu\Programs`).
    pub fn programdata_programs_root() -> PathBuf {
        resolve_known_folder_path(&FOLDERID_CommonPrograms).unwrap_or_else(|| {
            std::env::var_os("ProgramData")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
        })
    }

    /// Resolves all 4 Windows application sources dynamically via `SHGetKnownFolderPath`:
    /// 1. `FOLDERID_CommonPrograms` (recursive)
    /// 2. `FOLDERID_Programs` (recursive — WeChat, Clash Verge, VS Code, etc.)
    /// 3. `FOLDERID_Desktop` (strict Depth = 1, honors OneDrive & D:/E: folder redirection)
    /// 4. `FOLDERID_PublicDesktop` (strict Depth = 1)
    pub fn default_scan_roots() -> Vec<AppScanRoot> {
        let mut out = Vec::with_capacity(4);
        let mut seen = HashSet::new();

        let mut push_unique = |root: AppScanRoot| {
            let key = normalize_path_key(&root.path);
            if !key.is_empty() && seen.insert(key) {
                out.push(root);
            }
        };

        // 1. Machine-wide Start Menu Programs (recursive)
        push_unique(AppScanRoot::common_programs(Self::programdata_programs_root()));

        // 2. Current User Start Menu Programs (recursive)
        let user_programs = resolve_known_folder_path(&FOLDERID_Programs).or_else(|| {
            std::env::var_os("APPDATA").map(|ad| {
                PathBuf::from(ad)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs")
            })
        });
        if let Some(p) = user_programs {
            push_unique(AppScanRoot::user_programs(p));
        }

        // 3. Current User Desktop (strict Depth = 1, compatible with OneDrive / relocated Desktop)
        let user_desktop = resolve_known_folder_path(&FOLDERID_Desktop)
            .or_else(|| std::env::var_os("USERPROFILE").map(|up| PathBuf::from(up).join("Desktop")));
        if let Some(p) = user_desktop {
            push_unique(AppScanRoot::user_desktop(p));
        }

        // 4. Public Desktop (strict Depth = 1)
        let public_desktop = resolve_known_folder_path(&FOLDERID_PublicDesktop)
            .or_else(|| std::env::var_os("PUBLIC").map(|pub_dir| PathBuf::from(pub_dir).join("Desktop")));
        if let Some(p) = public_desktop {
            push_unique(AppScanRoot::public_desktop(p));
        }

        out
    }

    /// Returns the default 4 Start Menu & Desktop root paths resolved via `SHGetKnownFolderPath`.
    pub fn default_roots() -> Vec<PathBuf> {
        Self::default_scan_roots()
            .into_iter()
            .map(|r| r.path)
            .collect()
    }

    /// Creates a deferred [`SpotlightIndexer`] configured with all 4 dynamic Known Folder roots
    /// for both Spotlight and Apps Launcher **without** spawning any background thread or
    /// performing any disk I/O until [`Self::trigger_scan_after`] or [`Self::refresh`] is called.
    pub fn new_deferred() -> Self {
        let scan_roots = Self::default_scan_roots();
        Self::new_deferred_with_scan_roots(scan_roots.clone(), scan_roots)
    }

    /// Creates a deferred [`SpotlightIndexer`] with explicit [`AppScanRoot`] sets for Spotlight
    /// and Apps Launcher, performing zero disk I/O until triggered.
    pub fn new_deferred_with_scan_roots(
        roots: Vec<AppScanRoot>,
        launcher_roots: Vec<AppScanRoot>,
    ) -> Self {
        Self {
            roots: Arc::new(roots),
            launcher_roots: Arc::new(launcher_roots),
            apps: Arc::new(RwLock::new(Vec::new())),
            launcher_apps: Arc::new(RwLock::new(Vec::new())),
            ready: Arc::new(AtomicBool::new(false)),
            scan_scheduled: Arc::new(AtomicBool::new(false)),
            scan_started: Arc::new(AtomicBool::new(false)),
            deferred_signal: Arc::new((Mutex::new(DeferredScanSignal::Waiting), Condvar::new())),
            locale_is_zh: Arc::new(AtomicBool::new(detect_system_locale_is_zh())),
        }
    }

    /// Creates a deferred [`SpotlightIndexer`] with explicit `roots` and `launcher_roots`,
    /// performing zero disk I/O until [`Self::trigger_scan_after`] or [`Self::refresh`] is called.
    pub fn new_deferred_with_launcher_roots(
        roots: Vec<PathBuf>,
        launcher_roots: Vec<PathBuf>,
    ) -> Self {
        let s_roots = roots.into_iter().map(AppScanRoot::infer_from_path).collect();
        let l_roots = launcher_roots
            .into_iter()
            .map(AppScanRoot::infer_from_path)
            .collect();
        Self::new_deferred_with_scan_roots(s_roots, l_roots)
    }

    /// Creates a deferred [`SpotlightIndexer`] and immediately schedules its initial low-priority
    /// background scan to begin after `delay` (recommended `>= 300 ms`).
    pub fn start_delayed(delay: Duration) -> Self {
        let indexer = Self::new_deferred();
        indexer.trigger_scan_after(delay);
        indexer
    }

    /// Creates a deferred [`SpotlightIndexer`] for explicit `roots` / `launcher_roots` and
    /// schedules its initial low-priority background scan after `delay`.
    pub fn start_delayed_with_launcher_roots(
        roots: Vec<PathBuf>,
        launcher_roots: Vec<PathBuf>,
        delay: Duration,
    ) -> Self {
        let indexer = Self::new_deferred_with_launcher_roots(roots, launcher_roots);
        indexer.trigger_scan_after(delay);
        indexer
    }

    /// Starts scanning all 4 dynamic Start Menu & Desktop Known Folder directories on a
    /// background thread immediately for both Spotlight and Apps Launcher.
    pub fn start() -> Self {
        let scan_roots = Self::default_scan_roots();
        Self::start_with_scan_roots(scan_roots.clone(), scan_roots)
    }

    /// Starts scanning explicit [`AppScanRoot`] lists immediately on a background thread.
    pub fn start_with_scan_roots(
        roots: Vec<AppScanRoot>,
        launcher_roots: Vec<AppScanRoot>,
    ) -> Self {
        let indexer = Self::new_deferred_with_scan_roots(roots, launcher_roots);
        indexer.refresh();
        indexer
    }

    /// Starts scanning the provided root directories on a background thread (using the same roots
    /// for both Spotlight and Apps Launcher).
    pub fn start_with_roots(roots: Vec<PathBuf>) -> Self {
        Self::start_with_launcher_roots(roots.clone(), roots)
    }

    /// Starts scanning `roots` for Spotlight and `launcher_roots` exclusively for Apps Launcher.
    pub fn start_with_launcher_roots(roots: Vec<PathBuf>, launcher_roots: Vec<PathBuf>) -> Self {
        let indexer = Self::new_deferred_with_launcher_roots(roots, launcher_roots);
        indexer.refresh();
        indexer
    }

    /// Schedules the initial low-priority background shortcut scan after `delay`.
    ///
    /// Idempotent: subsequent calls after the initial scan has been scheduled or started are
    /// zero-cost no-ops, so calling this from Dock Frame-0 `on_frame_drawn` is completely safe.
    pub fn trigger_scan_after(&self, delay: Duration) {
        if self
            .scan_scheduled
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let roots = Arc::clone(&self.roots);
        let launcher_roots = Arc::clone(&self.launcher_roots);
        let apps = Arc::clone(&self.apps);
        let launcher_apps = Arc::clone(&self.launcher_apps);
        let ready = Arc::clone(&self.ready);
        let scan_started = Arc::clone(&self.scan_started);
        let deferred_signal = Arc::clone(&self.deferred_signal);

        let _ = thread::Builder::new()
            .name("shell-win32-spotlight-indexer-delayed".into())
            .spawn(move || {
                if !delay.is_zero() {
                    let deadline = Instant::now() + delay;
                    let (lock, cv) = &*deferred_signal;
                    let mut sig = lock.lock().unwrap_or_else(|e| e.into_inner());
                    while *sig == DeferredScanSignal::Waiting {
                        let now = Instant::now();
                        if now >= deadline {
                            break;
                        }
                        let (next_sig, timeout_res) = cv
                            .wait_timeout(sig, deadline.saturating_duration_since(now))
                            .unwrap_or_else(|e| e.into_inner());
                        sig = next_sig;
                        if timeout_res.timed_out() {
                            break;
                        }
                    }
                    if *sig == DeferredScanSignal::Cancelled || is_process_shutting_down() {
                        return;
                    }
                }
                if is_process_shutting_down() {
                    return;
                }
                run_background_shortcut_scan(
                    &roots,
                    &launcher_roots,
                    &apps,
                    &launcher_apps,
                    &ready,
                    &scan_started,
                );
            });
    }

    /// Ensures the initial shortcut scan starts immediately if the user opens Spotlight or Apps
    /// Launcher before the deferred startup timer expires.
    pub fn ensure_scan_started(&self) {
        if self.has_scan_started() {
            return;
        }
        if !self.scan_scheduled.load(Ordering::Acquire) {
            self.refresh();
            return;
        }
        let (lock, cv) = &*self.deferred_signal;
        let mut sig = lock.lock().unwrap_or_else(|e| e.into_inner());
        if *sig == DeferredScanSignal::Waiting {
            *sig = DeferredScanSignal::WakeNow;
            cv.notify_all();
        }
    }

    /// Returns `true` once a background disk scan has actually begun executing.
    pub fn has_scan_started(&self) -> bool {
        self.scan_started.load(Ordering::Acquire)
    }

    /// Updates the display locale (`true` = Chinese, `false` = English) used for built-in
    /// Spotlight command titles and subtitles.
    pub fn set_locale_is_zh(&self, is_zh: bool) {
        self.locale_is_zh.store(is_zh, Ordering::Release);
    }

    /// Returns the currently configured Spotlight display locale (`true` = Chinese).
    pub fn locale_is_zh(&self) -> bool {
        self.locale_is_zh.load(Ordering::Acquire)
    }

    /// Triggers an immediate asynchronous low-priority background rescan of all configured
    /// shortcut directories (cancelling any pending unstarted deferred timer).
    pub fn refresh(&self) {
        self.scan_scheduled.store(true, Ordering::Release);
        {
            let (lock, cv) = &*self.deferred_signal;
            let mut sig = lock.lock().unwrap_or_else(|e| e.into_inner());
            if *sig == DeferredScanSignal::Waiting {
                *sig = DeferredScanSignal::Cancelled;
                cv.notify_all();
            }
        }
        let roots = Arc::clone(&self.roots);
        let launcher_roots = Arc::clone(&self.launcher_roots);
        let apps = Arc::clone(&self.apps);
        let launcher_apps = Arc::clone(&self.launcher_apps);
        let ready = Arc::clone(&self.ready);
        let scan_started = Arc::clone(&self.scan_started);
        let _ = thread::Builder::new()
            .name("shell-win32-spotlight-indexer".into())
            .spawn(move || {
                run_background_shortcut_scan(
                    &roots,
                    &launcher_roots,
                    &apps,
                    &launcher_apps,
                    &ready,
                    &scan_started,
                );
            });
    }

    /// Returns `true` once the initial background scan has completed.
    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    /// Creates a pre-populated [`SpotlightIndexer`] without spawning background disk scans
    /// (useful for deterministic unit tests and offline previews).
    pub fn with_preloaded_apps(apps: Vec<SpotlightEntry>) -> Self {
        Self {
            roots: Arc::new(Vec::new()),
            launcher_roots: Arc::new(Vec::new()),
            apps: Arc::new(RwLock::new(apps.clone())),
            launcher_apps: Arc::new(RwLock::new(apps)),
            ready: Arc::new(AtomicBool::new(true)),
            scan_scheduled: Arc::new(AtomicBool::new(true)),
            scan_started: Arc::new(AtomicBool::new(true)),
            deferred_signal: Arc::new((Mutex::new(DeferredScanSignal::Cancelled), Condvar::new())),
            locale_is_zh: Arc::new(AtomicBool::new(detect_system_locale_is_zh())),
        }
    }

    /// Returns the number of indexed application shortcuts currently cached.
    pub fn app_count(&self) -> usize {
        self.apps.read().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Returns a deterministically sorted snapshot of all in-memory Spotlight-indexed applications
    /// without performing any filesystem I/O.
    pub fn list_apps_snapshot(&self) -> Vec<SpotlightEntry> {
        let mut apps = self.apps.read().unwrap_or_else(|e| e.into_inner()).clone();
        sort_apps_for_display(&mut apps);
        apps
    }

    /// Returns a deterministically sorted snapshot of the Dock Apps Launcher catalog sourced
    /// from all 4 dynamic Known Folders (Common Programs, User Programs, User Desktop Depth=1,
    /// Public Desktop Depth=1) with zero filesystem I/O.
    pub fn list_launcher_apps_snapshot(&self) -> Vec<SpotlightEntry> {
        let mut apps = self
            .launcher_apps
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        sort_apps_for_display(&mut apps);
        apps
    }

    /// Filters and ranks the in-memory Spotlight-indexed applications by `category` and `query`.
    pub fn search_apps_localized(
        &self,
        query: &str,
        category: AppCategory,
        is_zh: bool,
    ) -> Vec<SpotlightEntry> {
        let indexed = self.apps.read().unwrap_or_else(|e| e.into_inner()).clone();
        filter_and_rank_apps(&indexed, query, category, is_zh)
    }

    /// Filters and ranks the Dock Apps Launcher catalog across all 4 Known Folder sources
    /// by `category` and `query` (substring, fuzzy subsequence, and Chinese Pinyin initials).
    pub fn search_launcher_apps_localized(
        &self,
        query: &str,
        category: AppCategory,
        is_zh: bool,
    ) -> Vec<SpotlightEntry> {
        let indexed = self
            .launcher_apps
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        filter_and_rank_apps(&indexed, query, category, is_zh)
    }

    /// Searches Calculator, live `open_windows`, indexed applications, and built-in commands,
    /// returning at most `max_results` ranked [`SpotlightEntry`] items using [`Self::locale_is_zh`].
    pub fn search(
        &self,
        query: &str,
        open_windows: &[RunningWindowInfo],
        max_results: usize,
    ) -> Vec<SpotlightEntry> {
        self.search_localized(query, open_windows, max_results, self.locale_is_zh())
    }

    /// Searches with an explicit `is_zh` display locale while matching bilingual aliases.
    pub fn search_localized(
        &self,
        query: &str,
        open_windows: &[RunningWindowInfo],
        max_results: usize,
        is_zh: bool,
    ) -> Vec<SpotlightEntry> {
        if max_results == 0 {
            return Vec::new();
        }
        let indexed = self.apps.read().unwrap_or_else(|e| e.into_inner()).clone();
        rank_spotlight_results_localized(query, &indexed, open_windows, max_results, is_zh)
    }

    /// Convenience search overload accepting `&[DockAppEntry]` directly from `DockSnapshot::apps`.
    pub fn search_with_dock_apps(
        &self,
        query: &str,
        dock_apps: &[DockAppEntry],
        max_results: usize,
    ) -> Vec<SpotlightEntry> {
        self.search_with_dock_apps_localized(query, dock_apps, max_results, self.locale_is_zh())
    }

    /// Localized convenience search overload accepting `&[DockAppEntry]`.
    pub fn search_with_dock_apps_localized(
        &self,
        query: &str,
        dock_apps: &[DockAppEntry],
        max_results: usize,
        is_zh: bool,
    ) -> Vec<SpotlightEntry> {
        let mut open_windows = Vec::new();
        for app in dock_apps {
            if !app.is_running {
                continue;
            }
            if app.windows.is_empty() {
                for &hwnd in &app.hwnds {
                    open_windows.push(RunningWindowInfo {
                        hwnd,
                        app_id: app.app_id.clone(),
                        window_aumid: None,
                        process_aumid: None,
                        title: app.title.clone(),
                        app_name: app.title.clone(),
                        exe_path: app.exe_path.clone(),
                        profile_directory: None,
                        is_minimized: false,
                    });
                }
            } else {
                for w in &app.windows {
                    open_windows.push(RunningWindowInfo {
                        hwnd: w.hwnd,
                        app_id: app.app_id.clone(),
                        window_aumid: None,
                        process_aumid: None,
                        title: if w.title.is_empty() {
                            app.title.clone()
                        } else {
                            w.title.clone()
                        },
                        app_name: app.title.clone(),
                        exe_path: app.exe_path.clone(),
                        profile_directory: None,
                        is_minimized: w.is_minimized,
                    });
                }
            }
        }
        self.search_localized(query, &open_windows, max_results, is_zh)
    }
}

fn kind_priority(kind: SpotlightItemKind) -> u8 {
    match kind {
        SpotlightItemKind::Calculator => 4,
        SpotlightItemKind::OpenWindow => 3,
        SpotlightItemKind::Application => 2,
        SpotlightItemKind::Command => 1,
    }
}

#[cfg(test)]
fn rank_spotlight_results(
    query: &str,
    indexed_apps: &[SpotlightEntry],
    open_windows: &[RunningWindowInfo],
    max_results: usize,
) -> Vec<SpotlightEntry> {
    rank_spotlight_results_localized(query, indexed_apps, open_windows, max_results, false)
}

fn sort_apps_for_display(apps: &mut [SpotlightEntry]) {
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

fn rank_spotlight_results_localized(
    query: &str,
    indexed_apps: &[SpotlightEntry],
    open_windows: &[RunningWindowInfo],
    max_results: usize,
    is_zh: bool,
) -> Vec<SpotlightEntry> {
    let trimmed = query.trim();
    let mut results: Vec<(i32, SpotlightEntry)> = Vec::new();
    let open_win_prefix = if is_zh { "已打开窗口" } else { "Open Window" };
    let calc_prefix = if is_zh { "计算器" } else { "Calculator" };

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
        for cmd in builtin_commands_localized(is_zh) {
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

    // 4. Built-in Commands (bilingual Chinese + English alias matching)
    for cmd in builtin_commands_localized(is_zh) {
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

/// Returns `true` when `url` uses an allowed local game/client launch protocol (such as
/// `steam://rungameid/*` or `com.epicgames.launcher://*`), strictly rejecting web bookmarks and
/// documentation links (`http://`, `https://`, `file://`, `mailto:`, etc.).
pub fn is_supported_launch_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let Some((scheme, rest)) = lower.split_once("://") else {
        return false;
    };
    if scheme.is_empty() || rest.is_empty() {
        return false;
    }
    if matches!(
        scheme,
        "http"
            | "https"
            | "ftp"
            | "ftps"
            | "file"
            | "mailto"
            | "javascript"
            | "data"
            | "about"
            | "ms-help"
            | "help"
            | "edge"
            | "microsoft-edge"
            | "chrome"
            | "firefox"
    ) {
        return false;
    }
    match scheme {
        "steam" => rest.starts_with("rungameid/") || rest.starts_with("launch/"),
        "com.epicgames.launcher"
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
        | "amazon-games" => true,
        _ => false,
    }
}

/// Normalizes a shortcut command-line arguments string for cross-source deduplication:
/// trims whitespace, collapses internal whitespace runs, lowercases ASCII, and normalizes
/// redundant spacing around `=`.
pub fn normalize_shortcut_arguments(args: &str) -> String {
    let trimmed = args.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len());
    let mut in_quotes = false;
    let mut prev_ws = false;
    for ch in trimmed.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            out.push('"');
            prev_ws = false;
        } else if !in_quotes && ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_ws = false;
        }
    }
    out.trim().to_string()
}

/// Normalizes a launchable `.url` target for cross-source deduplication.
fn normalize_launch_url_key(url: &str) -> String {
    url.trim()
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

/// Canonicalizes a target executable path for cross-source deduplication (resolving 8.3 short
/// names / junctions when on disk and stripping extended `\\?\` prefixes).
fn canonical_target_key(path: &Path) -> String {
    if let Ok(canon) = std::fs::canonicalize(path) {
        let s = canon.to_string_lossy();
        let stripped = if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else if let Some(plain) = s.strip_prefix(r"\\?\") {
            plain.to_string()
        } else {
            s.into_owned()
        };
        return normalize_path_key(Path::new(&stripped));
    }
    normalize_path_key(path)
}

fn contains_ascii_word(haystack_lower: &str, needle: &str) -> bool {
    let h = haystack_lower.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return false;
    }
    let mut pos = 0usize;
    while let Some(rel) = haystack_lower[pos..].find(needle) {
        let start = pos + rel;
        let end = start + n.len();
        let before_ok = start == 0 || !h[start - 1].is_ascii_alphanumeric();
        let after_ok = end == h.len() || !h[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        pos = start + 1;
    }
    false
}

fn has_unins_digits_token(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("unins") {
        let start = pos + rel;
        let after = start + 5;
        if after + 3 <= bytes.len()
            && bytes[after].is_ascii_digit()
            && bytes[after + 1].is_ascii_digit()
            && bytes[after + 2].is_ascii_digit()
        {
            return true;
        }
        pos = start + 1;
    }
    false
}

fn is_blacklisted_title_or_target(
    title: &str,
    target_path: Option<&Path>,
    args_lower: &str,
) -> bool {
    let title_lower = title.trim().to_lowercase();
    if title_lower.is_empty() || title_lower.starts_with("~$") {
        return true;
    }

    // 1. Uninstallers in title or target filename.
    let target_name_lower = target_path
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    for text in [&title_lower, &target_name_lower] {
        if text.contains("uninstall")
            || text.contains("uninst")
            || text.contains("卸载")
            || text.contains("移除程序")
            || text.contains("删除程序")
            || has_unins_digits_token(text)
        {
            return true;
        }
    }
    if target_name_lower == "msiexec.exe"
        && (args_lower.contains("/x") || args_lower.contains("-x"))
    {
        return true;
    }

    // 2. Help documents, manuals, readmes, licenses, and plain text files.
    for kw in [
        "readme",
        "license",
        "licence",
        "documentation",
        "changelog",
        "release notes",
        "user manual",
        "online docs",
    ] {
        if contains_ascii_word(&title_lower, kw) {
            return true;
        }
    }
    for zh_kw in ["帮助文档", "使用说明", "自述文件", "许可协议", "更新日志", "用户手册"]
    {
        if title_lower.contains(zh_kw) {
            return true;
        }
    }

    if let Some(tp) = target_path {
        // Folder target shortcut.
        if tp.is_dir() {
            return true;
        }
        let target_ext = tp
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        // Help / documentation / archive / non-GUI script extensions.
        if matches!(
            target_ext.as_str(),
            "chm"
                | "hlp"
                | "pdf"
                | "md"
                | "markdown"
                | "txt"
                | "html"
                | "htm"
                | "mht"
                | "mhtml"
                | "rtf"
                | "doc"
                | "docx"
                | "xls"
                | "xlsx"
                | "ppt"
                | "pptx"
                | "log"
                | "ini"
                | "cfg"
                | "xml"
                | "json"
                | "yaml"
                | "yml"
                | "csv"
                | "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "bmp"
                | "svg"
                | "zip"
                | "rar"
                | "7z"
                | "tar"
                | "gz"
                | "bat"
                | "cmd"
                | "ps1"
                | "psm1"
                | "psd1"
                | "vbs"
                | "vbe"
                | "js"
                | "jse"
                | "wsf"
                | "wsh"
                | "reg"
                | "inf"
                | "py"
                | "rb"
                | "sh"
        ) {
            return true;
        }

        // Only allow real executable / shell-app targets when a target path is resolved.
        if !matches!(
            target_ext.as_str(),
            "exe" | "appref-ms" | "msc" | "cpl" | "com"
        ) {
            return true;
        }

        // Reject Windows Help viewers (`hh.exe`, `winhlp32.exe`).
        if matches!(target_name_lower.as_str(), "hh.exe" | "winhlp32.exe") {
            return true;
        }

        // Reject CLI shells launching helper scripts (`.bat`/`.cmd`/`.ps1`/`.vbs`/`.wsf`/`.js`)
        // while preserving interactive terminal shortcuts (`cmd.exe`, `powershell.exe`, `pwsh.exe`).
        if matches!(
            target_name_lower.as_str(),
            "cmd.exe" | "powershell.exe" | "pwsh.exe" | "wscript.exe" | "cscript.exe"
        ) && !args_lower.is_empty()
            && (target_name_lower == "wscript.exe"
                || target_name_lower == "cscript.exe"
                || [".bat", ".cmd", ".ps1", ".vbs", ".wsf", ".js"]
                    .iter()
                    .any(|ext_tok| args_lower.contains(ext_tok)))
        {
            return true;
        }

        // Reject `explorer.exe` shortcuts that open an ordinary filesystem folder.
        if target_name_lower == "explorer.exe" && !args_lower.is_empty() {
            let arg_clean = args_lower.trim_matches('"').trim();
            if !arg_clean.starts_with("shell:")
                && !arg_clean.starts_with("::")
                && (arg_clean.contains(":\\") || arg_clean.starts_with("\\\\"))
            {
                return true;
            }
        }
    }

    false
}

fn run_background_shortcut_scan(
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
    let display_target_name = meta
        .target_path
        .as_deref()
        .and_then(|tp| {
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

// ---------------------------------------------------------------------------
// Win32 Unicode Clipboard (`copy_text_to_clipboard`)
// ---------------------------------------------------------------------------

struct ClipboardGuard;
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Copies UTF-8 `text` to the Windows system clipboard as `CF_UNICODETEXT`.
pub fn copy_text_to_clipboard(text: &str) -> Result<()> {
    let wide_h = HSTRING::from(text);
    let wide: &[u16] = &wide_h;
    let byte_len = (wide.len() + 1) * size_of::<u16>();

    unsafe { OpenClipboard(None) }.map_err(|e| ShellWin32Error::win32("OpenClipboard", e))?;
    let _clip_guard = ClipboardGuard;

    unsafe { EmptyClipboard() }.map_err(|e| ShellWin32Error::win32("EmptyClipboard", e))?;

    let hglobal: HGLOBAL = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) }
        .map_err(|e| ShellWin32Error::win32("GlobalAlloc", e))?;
    let mut hglobal_guard = OwnedHGlobal::new(hglobal);

    let locked = unsafe { GlobalLock(hglobal_guard.handle()) } as *mut u16;
    if locked.is_null() {
        return Err(ShellWin32Error::InvalidState(
            "GlobalLock returned null".into(),
        ));
    }

    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr(), locked, wide.len());
        *locked.add(wide.len()) = 0;
        let _ = GlobalUnlock(hglobal_guard.handle());
    }

    unsafe {
        SetClipboardData(
            CF_UNICODETEXT.0 as u32,
            Some(HANDLE(hglobal_guard.handle().0)),
        )
    }
    .map_err(|e| ShellWin32Error::win32("SetClipboardData", e))?;

    // Ownership of `hglobal` transferred to the Windows clipboard on success.
    let _ = hglobal_guard.defuse();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_score_ranks_exact_prefix_substring_acronym_and_rejects_mismatch() {
        let exact = fuzzy_score("chrome", "Chrome").expect("exact should match");
        let prefix = fuzzy_score("chr", "Chrome").expect("prefix should match");
        let substr = fuzzy_score("rom", "Chrome").expect("substring should match");
        assert!(exact > prefix);
        assert!(prefix > substr);

        // Acronym & CamelCase matching
        let acronym = fuzzy_score("vsc", "Visual Studio Code").expect("acronym should match");
        let loose = fuzzy_score("vsc", "Very Slow Computerized").expect("subseq should match");
        assert!(acronym >= loose);
        assert!(fuzzy_score("erb", "Empty Recycle Bin").is_some());
        assert!(fuzzy_score("tm", "Task Manager").is_some());
        assert!(fuzzy_score("od", "OneDrive").is_some());

        // Chinese exact + Pinyin initial acronym matching
        assert!(fuzzy_score("微信", "微信").is_some());
        assert!(fuzzy_score("wx", "微信").is_some());
        assert!(fuzzy_score("txhy", "腾讯会议").is_some());
        assert!(fuzzy_score("jsq", "计算器").is_some());
        assert!(fuzzy_score("wyyyy", "网易云音乐").is_some());
        assert!(fuzzy_score("rwglq", "任务管理器").is_some());
        assert!(fuzzy_score("jsb", "记事本").is_some());

        // Non-match
        assert!(fuzzy_score("zzz", "Chrome").is_none());
        assert!(fuzzy_score("xyz", "").is_none());
    }

    #[test]
    fn calculator_evaluates_precedence_parens_unary_power_and_rejects_noise() {
        assert_eq!(evaluate_calculator("128 * 4.5").as_deref(), Some("576"));
        assert_eq!(evaluate_calculator("2 + 3 * 4").as_deref(), Some("14"));
        assert_eq!(evaluate_calculator("(2 + 3) * 4").as_deref(), Some("20"));
        assert_eq!(evaluate_calculator("-5 + 12").as_deref(), Some("7"));
        assert_eq!(evaluate_calculator("10 / 4").as_deref(), Some("2.5"));
        assert_eq!(evaluate_calculator("17 % 5").as_deref(), Some("2"));
        assert_eq!(evaluate_calculator("2 ^ 3 ^ 2").as_deref(), Some("512"));
        assert_eq!(evaluate_calculator("(-2) ^ 2").as_deref(), Some("4"));
        assert_eq!(evaluate_calculator("-2 ^ 2").as_deref(), Some("-4"));
        assert_eq!(evaluate_calculator("2 ^ -1").as_deref(), Some("0.5"));

        // Plain numbers, division by zero, and non-math text must return None
        assert_eq!(evaluate_calculator("2026"), None);
        assert_eq!(evaluate_calculator("10 / 0"), None);
        assert_eq!(evaluate_calculator("10 % 0"), None);
        assert_eq!(evaluate_calculator("chrome"), None);
        assert_eq!(evaluate_calculator("(1 + 2"), None);
    }

    #[test]
    fn spotlight_search_merges_calculator_windows_apps_and_commands() {
        let apps = vec![SpotlightEntry {
            id: "app:vscode".into(),
            title: "Visual Studio Code".into(),
            subtitle: "Application — Code.exe".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Developer,
            launch_path: Some(PathBuf::from(r"C:\VSCode\Code.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        }];
        let windows = vec![RunningWindowInfo {
            hwnd: 777,
            app_id: "code".into(),
            window_aumid: None,
            process_aumid: None,
            title: "main.rs - Visual Studio Code".into(),
            app_name: "Visual Studio Code".into(),
            exe_path: Some(PathBuf::from(r"C:\VSCode\Code.exe")),
            profile_directory: None,
            is_minimized: false,
        }];

        // Calculator ranks #1
        let calc_res = rank_spotlight_results("128 * 4.5", &apps, &windows, 8);
        assert_eq!(calc_res[0].kind, SpotlightItemKind::Calculator);
        assert_eq!(calc_res[0].title, "= 576");
        assert_eq!(calc_res[0].command_id.as_deref(), Some("576"));

        // Fuzzy query matches both open window and indexed app
        let vsc_res = rank_spotlight_results("vsc", &apps, &windows, 8);
        assert!(vsc_res.iter().any(|e| e.kind == SpotlightItemKind::OpenWindow));
        assert!(vsc_res.iter().any(|e| e.kind == SpotlightItemKind::Application));

        // Built-in commands match cleanly
        let cmd_res = rank_spotlight_results("empty recycle", &apps, &windows, 8);
        assert_eq!(cmd_res[0].kind, SpotlightItemKind::Command);
        assert_eq!(cmd_res[0].command_id.as_deref(), Some(CMD_EMPTY_RECYCLE_BIN));
    }

    #[test]
    fn bilingual_spotlight_commands_match_chinese_and_english_queries() {
        let zh_cmds = builtin_commands_localized(true);
        let en_cmds = builtin_commands_localized(false);
        assert_eq!(zh_cmds.len(), 8);
        assert_eq!(en_cmds.len(), 8);
        assert!(zh_cmds.iter().any(|c| c.command_id.as_deref() == Some(CMD_TOGGLE_LANGUAGE)));

        let cases = [
            ("锁屏", "lock", CMD_LOCK_SCREEN),
            ("睡眠", "sleep", CMD_SLEEP),
            ("清空废纸篓", "empty trash", CMD_EMPTY_RECYCLE_BIN),
            ("设置", "settings", CMD_SYSTEM_SETTINGS),
            ("任务管理器", "task manager", CMD_TASK_MANAGER),
            ("自动隐藏", "auto-hide", CMD_TOGGLE_DOCK_AUTOHIDE),
            ("语言", "language", CMD_TOGGLE_LANGUAGE),
            ("退出", "quit", CMD_QUIT_SHELL),
        ];

        for is_zh in [true, false] {
            for &(zh_q, en_q, expected_cmd) in &cases {
                let res_zh = rank_spotlight_results_localized(zh_q, &[], &[], 8, is_zh);
                assert!(
                    !res_zh.is_empty(),
                    "Chinese query '{zh_q}' should match under is_zh={is_zh}"
                );
                assert_eq!(
                    res_zh[0].command_id.as_deref(),
                    Some(expected_cmd),
                    "Chinese query '{zh_q}' top hit mismatch under is_zh={is_zh}"
                );

                let res_en = rank_spotlight_results_localized(en_q, &[], &[], 8, is_zh);
                assert!(
                    !res_en.is_empty(),
                    "English query '{en_q}' should match under is_zh={is_zh}"
                );
                assert_eq!(
                    res_en[0].command_id.as_deref(),
                    Some(expected_cmd),
                    "English query '{en_q}' top hit mismatch under is_zh={is_zh}"
                );
            }
        }
    }

    #[test]
    fn app_category_classification_and_apps_launcher_pinyin_search() {
        assert_eq!(
            classify_app_category(
                Some(Path::new(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Visual Studio Code\Visual Studio Code.lnk")),
                "Visual Studio Code",
                Some(Path::new(r"C:\Apps\VSCode\Code.exe")),
            ),
            AppCategory::Developer
        );
        assert_eq!(
            classify_app_category(None, "微信", Some(Path::new(r"C:\Tencent\Weixin\Weixin.exe"))),
            AppCategory::Social
        );
        assert_eq!(
            classify_app_category(None, "Steam", Some(Path::new(r"C:\Steam\steam.exe"))),
            AppCategory::Games
        );
        assert_eq!(
            classify_app_category(None, "网易云音乐", None),
            AppCategory::Media
        );
        assert_eq!(
            classify_app_category(None, "Google Chrome", Some(Path::new(r"C:\Chrome\chrome.exe"))),
            AppCategory::Productivity
        );
        assert_eq!(
            classify_app_category(
                Some(Path::new(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Administrative Tools\Services.lnk")),
                "Services",
                None,
            ),
            AppCategory::System
        );
        assert_eq!(
            classify_app_category(None, "计算器", Some(Path::new(r"C:\Windows\System32\calc.exe"))),
            AppCategory::Utilities
        );

        let mk_app = |id: &str, title: &str, exe: &str| {
            let exe_pb = PathBuf::from(exe);
            let cat = classify_app_category(None, title, Some(&exe_pb));
            SpotlightEntry {
                id: id.into(),
                title: title.into(),
                subtitle: format!("Application — {}", exe_pb.file_name().unwrap().to_string_lossy()),
                kind: SpotlightItemKind::Application,
                category: cat,
                launch_path: Some(exe_pb.clone()),
                hwnd: None,
                command_id: None,
                icon_path: Some(exe_pb),
                aumid: None,
            }
        };

        let indexer = SpotlightIndexer::with_preloaded_apps(vec![
            mk_app("app:wx", "微信", r"C:\Apps\Weixin.exe"),
            mk_app("app:vscode", "Visual Studio Code", r"C:\Apps\Code.exe"),
            mk_app("app:calc", "计算器", r"C:\Windows\calc.exe"),
            mk_app("app:steam", "Steam", r"C:\Apps\steam.exe"),
        ]);

        // Snapshot returns all 4 sorted deterministically with zero disk I/O.
        let snap = indexer.list_apps_snapshot();
        assert_eq!(snap.len(), 4);

        // Category filtering narrows strictly to matching category.
        let dev_only = indexer.search_apps_localized("", AppCategory::Developer, false);
        assert_eq!(dev_only.len(), 1);
        assert_eq!(dev_only[0].id, "app:vscode");

        // Pinyin initials search ("wx" -> 微信, "jsq" -> 计算器) and fuzzy English ("vsc").
        let wx_hits = indexer.search_apps_localized("wx", AppCategory::All, true);
        assert_eq!(wx_hits.len(), 1);
        assert_eq!(wx_hits[0].id, "app:wx");

        let jsq_hits = indexer.search_apps_localized("jsq", AppCategory::All, true);
        assert_eq!(jsq_hits.len(), 1);
        assert_eq!(jsq_hits[0].id, "app:calc");

        let vsc_hits = indexer.search_apps_localized("vsc", AppCategory::All, false);
        assert_eq!(vsc_hits.len(), 1);
        assert_eq!(vsc_hits[0].id, "app:vscode");

        // Category filter + query intersection respects explicit category.
        assert!(indexer.search_apps_localized("wx", AppCategory::Games, true).is_empty());
        assert_eq!(indexer.search_apps_localized("wx", AppCategory::Social, true).len(), 1);
    }

    #[test]
    fn launcher_catalog_scans_only_programdata_root_and_excludes_uninstallers_and_urls() {
        let base = std::env::temp_dir().join(format!(
            "rune_launcher_root_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let pd_root = base.join("programdata_programs");
        let pd_sub = pd_root.join("WeChat");
        let desktop_root = base.join("desktop");
        std::fs::create_dir_all(&pd_sub).expect("create pd_sub");
        std::fs::create_dir_all(&desktop_root).expect("create desktop_root");

        // ProgramData shortcuts: 2 real apps, 2 uninstallers, 1 web `.url` doc, 1 duplicate title.
        std::fs::write(pd_root.join("Argus.lnk"), b"stub").unwrap();
        std::fs::write(pd_sub.join("微信.lnk"), b"stub").unwrap();
        std::fs::write(pd_sub.join("卸载微信.lnk"), b"stub").unwrap();
        std::fs::write(pd_root.join("Uninstall Demo.lnk"), b"stub").unwrap();
        std::fs::write(pd_root.join("Online Docs.url"), b"[InternetShortcut]\nURL=https://example.com\n").unwrap();
        std::fs::write(pd_sub.join("Argus.lnk"), b"stub").unwrap();
        // Desktop-only shortcut must appear in Spotlight (`list_apps_snapshot`) but NOT Apps Launcher!
        std::fs::write(desktop_root.join("DesktopOnlyGame.lnk"), b"stub").unwrap();

        let indexer = SpotlightIndexer::start_with_launcher_roots(
            vec![pd_root.clone(), desktop_root.clone()],
            vec![pd_root.clone()],
        );
        for _ in 0..100 {
            if indexer.is_ready() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(indexer.is_ready(), "indexer finished scanning");

        let launcher_titles: Vec<String> = indexer
            .list_launcher_apps_snapshot()
            .into_iter()
            .map(|e| e.title)
            .collect();
        assert_eq!(
            launcher_titles,
            vec!["Argus".to_string(), "微信".to_string()],
            "Apps Launcher must only include deduplicated non-uninstaller .lnk items under ProgramData Programs"
        );

        let spotlight_titles: Vec<String> = indexer
            .list_apps_snapshot()
            .into_iter()
            .map(|e| e.title)
            .collect();
        assert!(
            spotlight_titles.iter().any(|t| t == "DesktopOnlyGame"),
            "Spotlight search must keep scanning Desktop shortcuts"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn deferred_indexer_does_not_scan_before_trigger_and_serves_commands_gracefully() {
        const {
            assert!(DEFAULT_SPOTLIGHT_SCAN_DELAY_MS >= 300);
        }

        let base = std::env::temp_dir().join(format!(
            "rune_deferred_indexer_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("create deferred test dir");
        std::fs::write(base.join("DeferredApp.lnk"), b"stub").unwrap();

        let indexer =
            SpotlightIndexer::new_deferred_with_launcher_roots(vec![base.clone()], vec![base.clone()]);

        // Must NOT scan or populate anything before trigger_scan_after is called.
        std::thread::sleep(Duration::from_millis(60));
        assert!(!indexer.has_scan_started(), "deferred indexer must not scan before trigger");
        assert!(!indexer.is_ready());
        assert_eq!(indexer.app_count(), 0);
        assert!(indexer.list_apps_snapshot().is_empty());
        assert!(indexer.list_launcher_apps_snapshot().is_empty());

        // Queries before scan completes must return built-in commands & calculator cleanly.
        let calc = indexer.search("12 + 30", &[], 8);
        assert_eq!(calc[0].kind, SpotlightItemKind::Calculator);
        assert_eq!(calc[0].title, "= 42");
        let cmds = indexer.search("lock", &[], 8);
        assert!(cmds.iter().any(|e| e.command_id.as_deref() == Some(CMD_LOCK_SCREEN)));

        // Trigger delayed scan (calling twice verifies idempotency).
        indexer.trigger_scan_after(Duration::from_millis(120));
        indexer.trigger_scan_after(Duration::from_millis(120));

        // Immediately after scheduling (well before 120ms), scan must still not have started.
        std::thread::sleep(Duration::from_millis(25));
        assert!(
            !indexer.has_scan_started(),
            "delayed scan must wait for delay duration before starting"
        );

        // After delay elapses, scan runs and discovers DeferredApp.
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !indexer.is_ready() {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(indexer.has_scan_started());
        assert!(indexer.is_ready());
        assert!(
            indexer
                .list_launcher_apps_snapshot()
                .iter()
                .any(|e| e.title == "DeferredApp")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn deferred_indexer_ensure_scan_started_wakes_delayed_timer_early() {
        let base = std::env::temp_dir().join(format!(
            "rune_deferred_wake_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("create wake test dir");
        std::fs::write(base.join("QuickWakeApp.lnk"), b"stub").unwrap();

        let indexer = SpotlightIndexer::start_delayed_with_launcher_roots(
            vec![base.clone()],
            vec![base.clone()],
            Duration::from_secs(30),
        );
        std::thread::sleep(Duration::from_millis(25));
        assert!(!indexer.has_scan_started());

        let t0 = Instant::now();
        indexer.ensure_scan_started();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !indexer.is_ready() {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(indexer.is_ready());
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "ensure_scan_started must wake delayed timer immediately instead of waiting 30s"
        );
        assert!(
            indexer
                .list_apps_snapshot()
                .iter()
                .any(|e| e.title == "QuickWakeApp")
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
