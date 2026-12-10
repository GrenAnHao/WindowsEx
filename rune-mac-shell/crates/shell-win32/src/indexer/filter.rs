use std::path::Path;

use crate::window_tracker::normalize_path_key;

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
pub(super) fn normalize_launch_url_key(url: &str) -> String {
    url.trim()
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

/// Canonicalizes a target executable path for cross-source deduplication (resolving 8.3 short
/// names / junctions when on disk and stripping extended `\\?\` prefixes).
pub(super) fn canonical_target_key(path: &Path) -> String {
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

fn is_blacklisted_title_or_doc_keyword(
    title_lower: &str,
    target_name_lower: &str,
    args_lower: &str,
) -> bool {
    for text in [title_lower, target_name_lower] {
        if text.contains("uninstall")
            || text.contains("uninst")
            || text.contains("卸载")
            || text.contains("移除程序")
            || text.contains("删除程序")
            || text.contains("解除安裝")
            || text.contains("移除程式")
            || text.contains("刪除程式")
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
        if contains_ascii_word(title_lower, kw) {
            return true;
        }
    }
    for zh_kw in [
        "帮助文档",
        "使用说明",
        "自述文件",
        "许可协议",
        "更新日志",
        "用户手册",
        "說明文件",
        "使用說明",
        "讀我檔案",
        "授權條款",
        "更新日誌",
        "使用者手冊",
    ] {
        if title_lower.contains(zh_kw) {
            return true;
        }
    }
    false
}

pub(super) fn is_blacklisted_title_or_target(
    title: &str,
    target_path: Option<&Path>,
    args_lower: &str,
) -> bool {
    let title_lower = title.trim().to_lowercase();
    if title_lower.is_empty() || title_lower.starts_with("~$") {
        return true;
    }

    let target_name_lower = target_path
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    if is_blacklisted_title_or_doc_keyword(&title_lower, &target_name_lower, args_lower) {
        return true;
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
