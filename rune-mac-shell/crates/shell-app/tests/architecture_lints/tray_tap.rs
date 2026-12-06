use crate::*;

/// Read-only `tray-readonly-tap` Gate 1 (Task 3.4):
/// 1. `WH_GETMESSAGE` is strictly confined to `crates/tray-tap-dll/src/` and
///    `crates/shell-win32/src/tray/tap_client.rs`.
/// 2. `SetWindowsHookExW` is strictly confined to the existing 3 low-level input hook files
///    (`shell-compositor/src/popover.rs`, `shell-win32/src/genie_hook.rs`,
///    `shell-win32/src/tray/popup_guard.rs`) plus `crates/tray-tap-dll/src/` and
///    `crates/shell-win32/src/tray/tap_client.rs`.
/// 3. Zero `CreateRemoteThread` anywhere in production code.
/// 4. Zero `WriteProcessMemory` anywhere outside frozen `crates/shell-win32/src/tray/core.rs`.
#[test]
fn redline_tray_tap_hook_and_injection_boundaries() {
    let crates_dir = workspace_crates_dir();
    let tap_dll_src = crates_dir.join("tray-tap-dll").join("src");
    let tap_client_rs = crates_dir
        .join("shell-win32")
        .join("src")
        .join("tray")
        .join("tap_client.rs");
    let frozen_tray_core_rs = crates_dir
        .join("shell-win32")
        .join("src")
        .join("tray")
        .join("core.rs");
    assert!(
        tap_client_rs.is_file(),
        "expected tray tap client at {}",
        tap_client_rs.display()
    );
    assert!(
        frozen_tray_core_rs.is_file(),
        "expected frozen tray core at {}",
        frozen_tray_core_rs.display()
    );

    let hook_allowlist = [
        crates_dir
            .join("shell-compositor")
            .join("src")
            .join("popover.rs"),
        crates_dir
            .join("shell-win32")
            .join("src")
            .join("genie_hook.rs"),
        crates_dir
            .join("shell-win32")
            .join("src")
            .join("tray")
            .join("popup_guard.rs"),
        tap_client_rs.clone(),
    ];

    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);
    assert!(!files.is_empty());

    let mut saw_tap_client_getmsg = false;
    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        let in_tap_dll = path.starts_with(&tap_dll_src);
        let is_tap_client = path == tap_client_rs;

        if prod.contains("CreateRemoteThread") {
            violations.push(format!(
                "{}: forbidden CreateRemoteThread injection API",
                path.display()
            ));
        }

        if prod.contains("WriteProcessMemory") && path != frozen_tray_core_rs {
            violations.push(format!(
                "{}: forbidden WriteProcessMemory outside frozen tray/core.rs",
                path.display()
            ));
        }

        if prod.contains("WH_GETMESSAGE") {
            if is_tap_client {
                saw_tap_client_getmsg = true;
            }
            if !in_tap_dll && !is_tap_client {
                violations.push(format!(
                    "{}: WH_GETMESSAGE is strictly confined to tray-tap-dll and tray/tap_client.rs",
                    path.display()
                ));
            }
        }

        if prod.contains("SetWindowsHookExW") && !in_tap_dll && !hook_allowlist.contains(&path) {
            violations.push(format!(
                "{}: SetWindowsHookExW outside documented hook allowlist",
                path.display()
            ));
        }
    }

    assert!(
        saw_tap_client_getmsg,
        "expected WH_GETMESSAGE host hook setup in {}",
        tap_client_rs.display()
    );
    assert!(
        violations.is_empty(),
        "tray-readonly-tap hook/injection redline violated: {violations:?}"
    );
}

/// Read-only `tray-readonly-tap` Gate 2 (Task 3.4):
/// `crates/tray-tap-dll/Cargo.toml` must build a `cdylib` (`tray_tap.dll`) with minimal Win32
/// dependencies only — zero `wgpu`, `rune`, `tokio`, or workspace UI/shell crates.
#[test]
fn redline_tray_tap_dll_minimal_dependencies() {
    let toml_path = workspace_crates_dir().join("tray-tap-dll").join("Cargo.toml");
    assert!(
        toml_path.is_file(),
        "expected tray-tap-dll manifest at {}",
        toml_path.display()
    );
    let raw = fs::read_to_string(&toml_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", toml_path.display()));
    let clean = strip_toml_comments(&raw);

    let has_cdylib = clean.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with("crate-type") && trimmed.contains("\"cdylib\"")
    });
    assert!(
        has_cdylib,
        "{} must declare a crate-type including \"cdylib\"",
        toml_path.display()
    );

    let forbidden_deps = [
        "wgpu",
        "rune",
        "tokio",
        "shell-ui",
        "shell-compositor",
        "shell-win32",
        "shell-app",
    ];
    let mut violations = Vec::new();
    let mut in_deps_section = false;
    for (line_idx, raw_line) in clean.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let header = line.trim_matches(|c| c == '[' || c == ']').trim();
            in_deps_section = header == "dependencies"
                || header == "dev-dependencies"
                || header == "build-dependencies"
                || header.ends_with(".dependencies")
                || header.ends_with(".dev-dependencies")
                || header.ends_with(".build-dependencies");
            continue;
        }
        if !in_deps_section {
            continue;
        }
        if let Some((key, _)) = line.split_once('=') {
            let dep_name = key.trim().trim_matches('"').trim_matches('\'');
            if forbidden_deps
                .iter()
                .any(|&f| dep_name == f || dep_name.starts_with(&format!("{f}-")))
            {
                violations.push(format!(
                    "{}:{}: forbidden heavy dependency `{dep_name}` in tray-tap-dll",
                    toml_path.display(),
                    line_idx + 1
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "tray-tap-dll minimal dependency redline violated: {violations:?}"
    );
}

