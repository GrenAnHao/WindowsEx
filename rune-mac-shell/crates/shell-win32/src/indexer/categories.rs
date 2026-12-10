use std::path::{Path, PathBuf};

/// Category of a Spotlight search result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotlightItemKind {
    Application,
    OpenWindow,
    Command,
    Calculator,
}

/// Deterministic application category used by the Dock Apps Launcher (`rune:apps`), classified
/// once during [`super::spotlight_indexer::SpotlightIndexer`] scanning from Start Menu subfolders
/// and app keywords with zero additional disk traversal.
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

const DEVELOPER_KEYWORDS: &[&str] = &[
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
    "開發",
];

const GAMES_KEYWORDS: &[&str] = &[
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
    "遊戲",
];

const SOCIAL_KEYWORDS: &[&str] = &[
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
    "郵件",
    "飞书",
    "飛書",
    "钉钉",
    "釘釘",
    "社交",
    "聊天",
    "通訊",
];

const MEDIA_KEYWORDS: &[&str] = &[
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
    "網易雲",
    "qq音乐",
    "qqmusic",
    "sodamusic",
    "汽水音乐",
    "bilibili",
    "哔哩哔哩",
    "嗶哩嗶哩",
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
    "影片",
    "音乐",
    "音樂",
    "媒体",
    "媒體",
];

const PRODUCTIVITY_KEYWORDS: &[&str] = &[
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
    "瀏覽器",
    "文档",
    "文件",
    "办公",
    "辦公",
    "笔记",
    "筆記",
    "日历",
    "行事曆",
];

const SYSTEM_KEYWORDS: &[&str] = &[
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
    "系統",
    "控制面板",
    "控制台",
    "任务管理器",
    "工作管理員",
    "设置",
    "設定",
    "管理工具",
    "系統管理工具",
    "裝置管理員",
    "磁碟管理",
    "事件檢視器",
    "windows 安全性",
];

const CATEGORY_RULES: &[(AppCategory, &[&str])] = &[
    (AppCategory::Developer, DEVELOPER_KEYWORDS),
    (AppCategory::Games, GAMES_KEYWORDS),
    (AppCategory::Social, SOCIAL_KEYWORDS),
    (AppCategory::Media, MEDIA_KEYWORDS),
    (AppCategory::Productivity, PRODUCTIVITY_KEYWORDS),
    (AppCategory::System, SYSTEM_KEYWORDS),
];

fn build_category_tokens(
    shortcut_path: Option<&Path>,
    title: &str,
    target_exe: Option<&Path>,
) -> String {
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
    tokens
}

/// Classifies an application deterministically from its optional Start Menu shortcut path
/// subfolder segments, display title, and target executable path into one of the 7 concrete
/// [`AppCategory`] variants (never returns [`AppCategory::All`]).
pub fn classify_app_category(
    shortcut_path: Option<&Path>,
    title: &str,
    target_exe: Option<&Path>,
) -> AppCategory {
    let tokens = build_category_tokens(shortcut_path, title, target_exe);
    for &(category, needles) in CATEGORY_RULES {
        if needles.iter().any(|n| tokens.contains(n)) {
            return category;
        }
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
