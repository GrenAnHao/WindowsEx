//! Layer 1 Automated Gate: Static Architectural & Security Redline Lints.
//!
//! Recursively scans production `.rs` source files across `crates/` (stripping comments and
//! `#[cfg(test)]` modules, skipping `tests/` directories) and enforces:
//! 1. No bare external `SendMessageW(` calls (must use `SendMessageTimeoutW` / `SendNotifyMessageW`).
//! 2. No `load_system_fonts` disk scans.
//! 3. No `SHAppBarMessage`, `ABE_BOTTOM`, or `SPI_SETWORKAREA` in Dock modules (and no `ABE_BOTTOM`
//!    anywhere in the workspace).
//! 4. No blocking WinRT `.get()` calls inside UI, compositor, or WinRT modules, and WinRT `.join()`
//!    strictly confined to `crates/shell-app/src/os_services/` MTA thread-pool paths.
//! 5. `GetIconInfo`, `OpenProcess`, and `VirtualAllocEx` strictly inside `shell-win32/src/raii`
//!    module (`raii.rs` or `raii/**/*.rs`), plus `GetIconInfo` / `OpenProcess` inside
//!    `tray-tap-dll/src/raii` (never `VirtualAllocEx` in `tray-tap-dll`).
//! 6. Every entry in `shell_ui::CONCENTRIC_CORNER_SPECS` obeys `|R_outer - (R_inner + Pad)| <= 1.0`.
//! 7. Pure UI crates (`shell-ui`, `macos-kit`, `macos-kit-studio`) have zero `windows*` dependencies
//!    and enforce `#![forbid(unsafe_code)]`; workspace never depends on competing `windows-*` UI
//!    crates (`windows-window`, `windows-reactor`, `windows-canvas`, `windows-composition`,
//!    `windows-animation`).
//! 8. Zero hand-rolled `#[link(...)]` / `extern "system" {` blocks (unexposed APIs use
//!    `windows_link::link!`) and zero raw `RegOpenKeyExW` / `RegQueryValueExW` / `RegSetValueExW` /
//!    `GetVersionExW` / `RtlGetVersion` calls in production code.
//! 9. WPN Takeover safety: zero writes to `PushNotifications\ToastEnabled` or
//!    `Notifications\Settings\<AUMID>\Enabled` (which drop notifications at platform level);
//!    `sqlite3_open_v2` strictly confined to `crates/shell-app/src/os_services/wpn/wpndb.rs`;
//!    `windows_link::link!` strictly confined to the explicit NTDLL allowlist (including `wnf.rs`).
//! 10. Read-only `tray-readonly-tap` boundaries: `WH_GETMESSAGE` strictly confined to
//!     `crates/tray-tap-dll/src/` and `crates/shell-win32/src/tray/tap_client.rs`; `SetWindowsHookExW`
//!     confined to documented hook allowlist; zero `CreateRemoteThread`; zero new
//!     `WriteProcessMemory` outside frozen `crates/shell-win32/src/tray/core.rs`; minimal
//!     dependencies in `crates/tray-tap-dll/Cargo.toml` (zero `wgpu`/`rune`/`tokio`/workspace UI).

use std::fs;
use std::path::{Path, PathBuf};

mod size_budget;

mod agents_md;
mod concentric;
mod crate_deps;
mod explorer_guard;
mod frozen_assets;
mod tray_tap;
mod ui_invariants;
mod win32_safety;
mod wpn_safety;

pub(crate) fn workspace_crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/ parent")
        .to_path_buf()
}

pub(crate) fn collect_prod_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "tests" || n == "target") {
                continue;
            }
            collect_prod_rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs")
            && !path.file_name().is_some_and(|n| n == "tests.rs")
        {
            out.push(path);
        }
    }
}

/// Collects production `.rs` files under every `crates/<crate>/src/` directory.
pub(crate) fn collect_all_crate_src_files() -> Vec<PathBuf> {
    let crates_dir = workspace_crates_dir();
    let mut files = Vec::new();
    for entry in fs::read_dir(&crates_dir).expect("read crates dir").flatten() {
        collect_prod_rs_files(&entry.path().join("src"), &mut files);
    }
    files.sort();
    files
}

pub(crate) fn crates_rel(path: &Path) -> String {
    path.strip_prefix(workspace_crates_dir())
        .expect("under crates/")
        .to_string_lossy()
        .replace('\\', "/")
}

/// Collects all production `.rs` source files for `crates/<crate_name>/src/<module_name>`,
/// matching both single-file (`<module_name>.rs`) and directory (`<module_name>/**/*.rs`) modules.
pub(crate) fn module_sources(crate_name: &str, module_name: &str) -> Vec<PathBuf> {
    let src_dir = workspace_crates_dir().join(crate_name).join("src");
    let mut out = Vec::new();
    let single_file = src_dir.join(format!("{module_name}.rs"));
    if single_file.is_file() {
        out.push(single_file);
    }
    let mod_dir = src_dir.join(module_name);
    if mod_dir.is_dir() {
        collect_prod_rs_files(&mod_dir, &mut out);
    }
    out.sort();
    out
}

/// Returns `true` when `path` belongs to `crates/<crate_name>/src/<module_name>` (either
/// `<module_name>.rs` or any `.rs` file inside `<module_name>/`).
pub(crate) fn is_in_module(path: &Path, crate_name: &str, module_name: &str) -> bool {
    let src_dir = workspace_crates_dir().join(crate_name).join("src");
    path == src_dir.join(format!("{module_name}.rs")) || path.starts_with(src_dir.join(module_name))
}

/// Collects all production `.rs` source files belonging to `shell-app`'s entrypoint and extracted
/// `app` orchestration modules (`src/main.rs`, `src/main/**/*.rs`, `src/app.rs`, `src/app/**/*.rs`).
pub(crate) fn shell_app_main_sources() -> Vec<PathBuf> {
    let mut out = module_sources("shell-app", "main");
    out.extend(module_sources("shell-app", "app"));
    out.sort();
    out
}

/// Strips `//` line comments, `/* ... */` block comments, and any `#[cfg(test)] mod ... { ... }`
/// inline test modules so lints verify production code paths cleanly.
pub(crate) fn strip_comments_and_inline_tests(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut no_comments = Vec::with_capacity(len);
    let mut i = 0usize;
    let mut in_string = false;
    let mut raw_hashes: Option<usize> = None;
    let mut block_depth = 0usize;

    while i < len {
        if block_depth > 0 {
            if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                block_depth += 1;
                i += 2;
                continue;
            }
            if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                i += 2;
                continue;
            }
            if bytes[i] == b'\n' {
                no_comments.push(b'\n');
            }
            i += 1;
            continue;
        }

        if let Some(hashes) = raw_hashes {
            no_comments.push(bytes[i]);
            if bytes[i] == b'"' {
                let mut matched = 0usize;
                while matched < hashes && i + 1 + matched < len && bytes[i + 1 + matched] == b'#'
                {
                    matched += 1;
                }
                if matched == hashes {
                    no_comments.extend(std::iter::repeat_n(b'#', hashes));
                    i += 1 + hashes;
                    raw_hashes = None;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        if in_string {
            no_comments.push(bytes[i]);
            if bytes[i] == b'\\' && i + 1 < len {
                no_comments.push(bytes[i + 1]);
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            block_depth = 1;
            i += 2;
            continue;
        }

        // Raw string literals (`r"..."`, `r#"..."#`, `br"..."`, `br#"..."#`) not preceded by ident.
        let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if !prev_is_ident && (bytes[i] == b'r' || (bytes[i] == b'b' && i + 1 < len && bytes[i + 1] == b'r')) {
            let prefix_len = if bytes[i] == b'b' { 2 } else { 1 };
            let mut j = i + prefix_len;
            while j < len && bytes[j] == b'#' {
                j += 1;
            }
            if j < len && bytes[j] == b'"' {
                no_comments.extend_from_slice(&bytes[i..=j]);
                raw_hashes = Some(j - (i + prefix_len));
                i = j + 1;
                continue;
            }
        }

        // Char literals (`'"'`, `'\''`, `'\\'`, `'x'`, `'\u{...}'`) without misparsing lifetimes `'a`.
        if bytes[i] == b'\'' && i + 1 < len {
            if bytes[i + 1] == b'\\' {
                let mut k = i + 3;
                let mut matched = false;
                while k < len && k <= i + 16 && bytes[k] != b'\n' {
                    if bytes[k] == b'\'' {
                        no_comments.extend_from_slice(&bytes[i..=k]);
                        i = k + 1;
                        matched = true;
                        break;
                    }
                    k += 1;
                }
                if matched {
                    continue;
                }
            } else if let Some(ch) = src[i + 1..].chars().next() {
                let end = i + 1 + ch.len_utf8();
                if end < len && bytes[end] == b'\'' {
                    no_comments.extend_from_slice(&bytes[i..=end]);
                    i = end + 1;
                    continue;
                }
            }
        }

        if bytes[i] == b'"' {
            in_string = true;
        }
        no_comments.push(bytes[i]);
        i += 1;
    }

    let no_comments = String::from_utf8_lossy(&no_comments).into_owned();

    // Strip any `#[cfg(test)]` item blocks (`{ ... }`) or semicolon declarations (`mod tests;`,
    // `static ...;`), respecting `[...]` / `(...)` nesting so array types like `[f32; 4]` don't
    // terminate early.
    let mut out = String::with_capacity(no_comments.len());
    let mut rest = no_comments.as_str();
    while let Some(pos) = rest.find("#[cfg(test)]") {
        out.push_str(&rest[..pos]);
        let after_attr = &rest[pos + "#[cfg(test)]".len()..];
        let bytes = after_attr.as_bytes();
        let mut idx = 0usize;
        let mut bracket_depth = 0usize;
        let mut paren_depth = 0usize;
        let mut end_idx = after_attr.len();
        let mut found_delimiter = false;
        while idx < bytes.len() {
            match bytes[idx] {
                b'[' => bracket_depth += 1,
                b']' => bracket_depth = bracket_depth.saturating_sub(1),
                b'(' => paren_depth += 1,
                b')' => paren_depth = paren_depth.saturating_sub(1),
                b';' if bracket_depth == 0 && paren_depth == 0 => {
                    end_idx = idx + 1;
                    found_delimiter = true;
                    break;
                }
                b'{' if bracket_depth == 0 && paren_depth == 0 => {
                    let mut depth = 0usize;
                    for (rel, ch) in after_attr[idx..].char_indices() {
                        match ch {
                            '{' => depth += 1,
                            '}' => {
                                depth = depth.saturating_sub(1);
                                if depth == 0 {
                                    end_idx = idx + rel + 1;
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    found_delimiter = true;
                    break;
                }
                _ => {}
            }
            idx += 1;
        }
        if !found_delimiter {
            rest = after_attr;
            break;
        }
        rest = &after_attr[end_idx..];
    }
    out.push_str(rest);
    out
}


pub(crate) fn strip_toml_comments(src: &str) -> String {
    src.lines()
        .map(|line| line.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
}

