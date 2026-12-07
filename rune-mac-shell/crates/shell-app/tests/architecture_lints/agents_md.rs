use crate::*;

/// Extracts inline backticked spans from Markdown text (ignoring fenced code blocks).
fn extract_markdown_backtick_spans(md: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for (line_idx, raw_line) in md.lines().enumerate() {
        let trimmed = raw_line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let bytes = raw_line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let start = i + 1;
                if let Some(rel_end) = raw_line[start..].find('`') {
                    let span = raw_line[start..start + rel_end].trim();
                    if !span.is_empty() {
                        out.push((line_idx + 1, span.to_string()));
                    }
                    i = start + rel_end + 1;
                    continue;
                }
            }
            i += 1;
        }
    }
    out
}

/// Resolves whether a backticked workspace path from `AGENTS.md` exists on disk.
///
/// - Exact file paths (`foo.rs`, `docs/BAR.md`) must exist as exact files so deleted files renamed
///   to directory modules (e.g. stale `tray.rs` after moving to `tray/`) are caught immediately.
/// - Module directory paths ending in `/` (e.g. `crates/shell-win32/src/explorer_guard/`) match
///   either an existing directory (`foo/`) or a single-file Rust module (`foo.rs`).
fn agents_md_path_exists(repo_root: &Path, cargo_workspace_root: &Path, raw: &str) -> bool {
    let base = if raw.starts_with("crates/") || raw.starts_with("vendor/") {
        cargo_workspace_root
    } else {
        repo_root
    };

    if let Some(without_slash) = raw.strip_suffix('/') {
        let dir_path = base.join(without_slash);
        let rs_fallback = base.join(format!("{without_slash}.rs"));
        dir_path.is_dir() || rs_fallback.is_file()
    } else {
        let target = base.join(raw);
        if raw.ends_with(".rs") || raw.ends_with(".md") || raw.ends_with(".wgsl") {
            target.is_file()
        } else {
            target.exists()
        }
    }
}

/// Structure Optimization Gate (Task 4.6):
/// Every backticked path in `AGENTS.md` beginning with `crates/`, `docs/`, `.agents/`, or
/// `vendor/` must resolve to an existing file or module directory, and `AGENTS.md` itself must
/// stay within the post-ablation budget (`<= 2,500` chars, every line `<= 400` chars).
#[test]
fn redline_agents_md_paths_exist_and_size_budget_holds() {
    let crates_dir = workspace_crates_dir();
    let cargo_workspace_root = crates_dir.parent().expect("cargo workspace root");
    let repo_root = cargo_workspace_root
        .parent()
        .expect("WindowsEx repository root");
    let agents_md_path = repo_root.join("AGENTS.md");
    assert!(
        agents_md_path.is_file(),
        "expected repository AGENTS.md at {}",
        agents_md_path.display()
    );

    let raw = fs::read_to_string(&agents_md_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", agents_md_path.display()));
    let char_count = raw.chars().count();
    assert!(
        char_count <= 2_500,
        "AGENTS.md exceeds 2,500-character budget: {char_count} chars"
    );

    let mut long_lines = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let len = line.chars().count();
        if len > 400 {
            long_lines.push(format!("line {} has {len} chars (> 400)", idx + 1));
        }
    }
    assert!(
        long_lines.is_empty(),
        "AGENTS.md exceeds 400-char single-line limit: {long_lines:?}"
    );

    let mut missing = Vec::new();
    for (line_no, span) in extract_markdown_backtick_spans(&raw) {
        let is_tracked_prefix = span.starts_with("crates/")
            || span.starts_with("docs/")
            || span.starts_with(".agents/")
            || span.starts_with("vendor/");
        if !is_tracked_prefix {
            continue;
        }
        // Skip glob patterns or placeholders such as `crates/*/src/**/*.rs` or `<AUMID>`.
        if span.contains(char::is_whitespace)
            || span.contains('*')
            || span.contains('<')
            || span.contains('>')
            || span.contains('{')
            || span.contains('}')
        {
            continue;
        }
        if !agents_md_path_exists(repo_root, cargo_workspace_root, &span) {
            missing.push(format!("AGENTS.md:{line_no}: missing path `{span}`"));
        }
    }

    assert!(
        missing.is_empty(),
        "AGENTS.md path anti-rot check failed: {missing:?}"
    );

    // Negative check: a stale file path whose module was split into a directory must fail.
    assert!(
        !agents_md_path_exists(repo_root, cargo_workspace_root, "crates/shell-win32/src/tray.rs"),
        "stale file path crates/shell-win32/src/tray.rs must be rejected"
    );
    assert!(
        agents_md_path_exists(repo_root, cargo_workspace_root, "crates/shell-win32/src/tray/"),
        "directory module path crates/shell-win32/src/tray/ must be accepted"
    );

    // Typed Rust constant invariants replacing markdown-text checks.
    const {
        assert!(shell_ui::CONTROL_CENTER_TOTAL_HEIGHT_DIP == 462.0);
        assert!(shell_ui::MENUBAR_LIGHT_LUMA_HIGH > shell_ui::MENUBAR_LIGHT_LUMA_LOW);
    }
    assert!(shell_ui::MotionConfig::default().tunables.reduce_motion_fade_ms <= 80);
}

