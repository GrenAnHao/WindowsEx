use crate::*;

/// Gate 13: Never kill `explorer.exe` or write `Winlogon` registry keys in production code.
#[test]
fn redline_never_kills_explorer_or_writes_winlogon() {
    let crates_dir = workspace_crates_dir();
    let controls_rs = crates_dir.join("shell-win32").join("src").join("controls.rs");
    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);
    assert!(!files.is_empty());

    let mut saw_controls_guard = false;
    let mut violations = Vec::new();
    for path in files {
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(&path).expect("read production .rs"),
        );
        let lower = prod.to_ascii_lowercase();

        if path == controls_rs {
            if prod.contains("is_protected_system_process") && lower.contains("\"explorer.exe\"") {
                saw_controls_guard = true;
            }
        } else {
            let touches_winlogon_key = lower.contains("currentversion\\winlogon")
                || lower.contains("currentversion\\\\winlogon")
                || lower.contains("currentversion/winlogon")
                || (lower.contains("winlogon")
                    && !lower.contains("usewinlogoncredentials")
                    && (lower.contains("local_machine")
                        || lower.contains("hklm")
                        || lower.contains("windows nt")));
            if touches_winlogon_key {
                violations.push(format!(
                    "{}: forbidden Winlogon registry reference",
                    path.display()
                ));
            }
        }

        if lower.contains("taskkill") && lower.contains("explorer") {
            violations.push(format!("{}: forbidden taskkill + explorer", path.display()));
        }

        if prod.contains("TerminateProcess") && path != controls_rs {
            violations.push(format!(
                "{}: TerminateProcess strictly confined to controls.rs safe guard",
                path.display()
            ));
        }
    }

    assert!(
        saw_controls_guard,
        "expected is_protected_system_process rejecting explorer.exe in {}",
        controls_rs.display()
    );
    assert!(
        violations.is_empty(),
        "explorer.exe / Winlogon safety redline violated: {violations:?}"
    );
}

/// Gate 14: `ExplorerGuard` preserves all 4 fail-safe restoration paths (`panic::set_hook`,
/// `SetConsoleCtrlHandler`, `Drop`, `RegisterHotKey` calling `emergency_restore_all`) and CLI
/// headless flags bypass live shell takeover (`is_headless`).
#[test]
fn redline_explorer_guard_four_failsafe_paths_and_headless_safety() {
    let eg_files = module_sources("shell-win32", "explorer_guard");
    assert!(
        !eg_files.is_empty(),
        "expected crates/shell-win32/src/explorer_guard/ module"
    );
    let mut combined = String::new();
    for path in &eg_files {
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(path).expect("read explorer_guard source"),
        );
        combined.push_str(&prod);
        combined.push('\n');
    }

    for required in [
        "std::panic::set_hook",
        "SetConsoleCtrlHandler",
        "impl Drop for ExplorerGuard",
        "RegisterHotKey",
        "emergency_restore_all",
    ] {
        assert!(
            combined.contains(required),
            "explorer_guard missing required fail-safe element `{required}`"
        );
    }

    let crates_dir = workspace_crates_dir();
    let cli_rs = crates_dir.join("shell-app").join("src").join("cli.rs");
    let cli_prod = strip_comments_and_inline_tests(&fs::read_to_string(&cli_rs).expect("cli.rs"));
    for flag in [
        "\"--snap\"",
        "\"--tree\"",
        "\"--list-windows\"",
        "\"--desktop\"",
        "\"--script\"",
        "\"--list-tray\"",
    ] {
        assert!(
            cli_prod.contains(flag),
            "cli.rs headless/console detection missing flag {flag}"
        );
    }
    assert!(
        cli_prod.contains("pub fn is_headless"),
        "cli.rs must define pub fn is_headless"
    );

    let main_rs = crates_dir.join("shell-app").join("src").join("main.rs");
    let main_prod = strip_comments_and_inline_tests(&fs::read_to_string(&main_rs).expect("main.rs"));
    assert!(
        main_prod.contains("let is_headless = cli.is_headless();"),
        "shell-app/src/main.rs must resolve cli.is_headless() early"
    );
    assert!(
        main_prod.contains("!is_headless"),
        "shell-app/src/main.rs must gate live shell takeover behind !is_headless"
    );
}

