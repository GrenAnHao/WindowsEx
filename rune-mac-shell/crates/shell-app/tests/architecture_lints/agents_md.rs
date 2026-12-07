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
/// stay within the post-ablation budget (`<= 800` chars, every line `<= 400` chars).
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
        char_count <= 800,
        "AGENTS.md exceeds 800-character budget: {char_count} chars"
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

fn repo_root_dir() -> PathBuf {
    workspace_crates_dir()
        .parent()
        .expect("cargo workspace root")
        .parent()
        .expect("WindowsEx repository root")
        .to_path_buf()
}

fn normalize_rel_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn collect_markdown_files_under(
    repo_root: &Path,
    dir: &Path,
    skip_rel_prefixes: &[&str],
    out: &mut Vec<String>,
) {
    if !dir.is_dir() {
        return;
    }
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", dir.display()));
    for entry in entries.flatten() {
        let path = entry.path();
        let rel = normalize_rel_path(repo_root, &path);
        if skip_rel_prefixes
            .iter()
            .any(|prefix| rel == *prefix || rel.starts_with(&format!("{prefix}/")))
        {
            continue;
        }
        if path.is_dir() {
            collect_markdown_files_under(repo_root, &path, skip_rel_prefixes, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        {
            out.push(rel);
        }
    }
}

fn collect_agent_doc_and_skill_paths(repo_root: &Path) -> Vec<String> {
    let mut paths = Vec::new();
    collect_markdown_files_under(repo_root, &repo_root.join(".agents"), &[], &mut paths);
    collect_markdown_files_under(
        repo_root,
        &repo_root.join("docs"),
        &["docs/assets", "docs/macos27-audit"],
        &mut paths,
    );
    paths.sort();
    paths
}

fn check_agent_prose_byte_budget(entries: &[(&str, usize)], max_bytes: usize) -> Result<usize, String> {
    let total: usize = entries.iter().map(|(_, bytes)| *bytes).sum();
    if total > max_bytes {
        let breakdown: Vec<String> = entries
            .iter()
            .map(|(path, bytes)| format!("{path}={bytes}B"))
            .collect();
        return Err(format!(
            "agent-facing prose total {total}B exceeds {max_bytes}B budget: {}",
            breakdown.join(", ")
        ));
    }
    Ok(total)
}

fn find_unreferenced_agent_docs(agents_md: &str, doc_paths: &[&str]) -> Vec<String> {
    let spans: std::collections::BTreeSet<String> = extract_markdown_backtick_spans(agents_md)
        .into_iter()
        .map(|(_, span)| span.replace('\\', "/").trim_start_matches("./").to_string())
        .collect();
    doc_paths
        .iter()
        .filter(|path| !spans.contains(**path))
        .map(|path| (*path).to_string())
        .collect()
}

/// Gate 27 (Post-Ablation): total byte size of `AGENTS.md` + `.agents/**/*.md` + `docs/*.md`
/// (excluding `docs/assets/` and `docs/macos27-audit/`) must stay within `1_024` bytes.
#[test]
fn redline_agent_facing_prose_total_byte_budget() {
    const MAX_AGENT_PROSE_BYTES: usize = 1_024;

    assert!(check_agent_prose_byte_budget(&[("AGENTS.md", 1_025)], MAX_AGENT_PROSE_BYTES).is_err());
    assert_eq!(
        check_agent_prose_byte_budget(&[("AGENTS.md", 1_024)], MAX_AGENT_PROSE_BYTES),
        Ok(1_024)
    );

    let repo_root = repo_root_dir();
    let mut rel_paths = Vec::new();
    let agents_md = repo_root.join("AGENTS.md");
    if agents_md.is_file() {
        rel_paths.push("AGENTS.md".to_string());
    }
    rel_paths.extend(collect_agent_doc_and_skill_paths(&repo_root));

    let measured: Vec<(String, usize)> = rel_paths
        .into_iter()
        .map(|rel| {
            let path = repo_root.join(&rel);
            let bytes = fs::read(&path)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
                .len();
            (rel, bytes)
        })
        .collect();
    let borrowed: Vec<(&str, usize)> = measured.iter().map(|(p, b)| (p.as_str(), *b)).collect();
    check_agent_prose_byte_budget(&borrowed, MAX_AGENT_PROSE_BYTES).unwrap_or_else(|msg| panic!("{msg}"));
}

/// Gate 28 (Post-Ablation): every markdown document in `.agents/**/*.md` or `docs/*.md`
/// (excluding `docs/assets/` and `docs/macos27-audit/`) must be explicitly backtick-referenced
/// in `AGENTS.md` so no unindexed shadow prompt prose accumulates.
#[test]
fn redline_every_agent_doc_and_skill_referenced_by_agents_md() {
    let unreferenced_sample = find_unreferenced_agent_docs(
        "# Rules\nOnly `docs/INDEXED.md` is listed here.\n",
        &[
            "docs/INDEXED.md",
            "docs/ORPHAN.md",
            ".agents/skills/ghost/SKILL.md",
        ],
    );
    assert_eq!(
        unreferenced_sample,
        vec![
            "docs/ORPHAN.md".to_string(),
            ".agents/skills/ghost/SKILL.md".to_string(),
        ]
    );

    let repo_root = repo_root_dir();
    let agents_md = fs::read_to_string(repo_root.join("AGENTS.md"))
        .unwrap_or_else(|e| panic!("failed to read AGENTS.md: {e}"));
    let doc_paths = collect_agent_doc_and_skill_paths(&repo_root);
    let borrowed: Vec<&str> = doc_paths.iter().map(String::as_str).collect();
    let violations = find_unreferenced_agent_docs(&agents_md, &borrowed);
    assert!(
        violations.is_empty(),
        "agent docs/skills not backtick-referenced in AGENTS.md: {violations:?}"
    );
}

