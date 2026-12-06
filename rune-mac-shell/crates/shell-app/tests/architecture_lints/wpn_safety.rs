use crate::*;

/// WPN Takeover Gate 1: Never write `PushNotifications\ToastEnabled` or per-app
/// `Notifications\Settings\<AUMID>\Enabled` — both cause `WpnUserService` to silently drop
/// notifications instead of merely suppressing native popup banners.
#[test]
fn redline_wpn_never_writes_drop_inducing_notification_registry_keys() {
    let mut files = Vec::new();
    collect_prod_rs_files(&workspace_crates_dir(), &mut files);
    assert!(!files.is_empty());

    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        let lower = prod.to_ascii_lowercase();

        if lower.contains("pushnotifications\\toastenabled")
            || lower.contains("pushnotifications/toastenabled")
            || (lower.contains("pushnotifications") && lower.contains("toastenabled"))
            || lower.contains("\"toastenabled\"")
        {
            violations.push(format!(
                "{}: forbidden reference to PushNotifications\\ToastEnabled",
                path.display()
            ));
        }

        // Reject per-app `Notifications\Settings\<AUMID>\Enabled` writes (allowing only the
        // global `NOC_GLOBAL_SETTING_TOASTS_ENABLED` toggle under `Notifications\Settings`).
        let touches_notif_settings = lower.contains("notifications\\settings")
            || lower.contains("notifications\\\\settings")
            || lower.contains("notifications/settings");
        if touches_notif_settings {
            for (line_idx, line) in prod.lines().enumerate() {
                let line_lower = line.to_ascii_lowercase();
                if line_lower.contains("set_u32(\"enabled\"")
                    || line_lower.contains("set_u32( \"enabled\"")
                    || line_lower.contains("set_dword(\"enabled\"")
                    || line_lower.contains("\\settings\\") && line_lower.contains("\\enabled")
                {
                    violations.push(format!(
                        "{}:{}: forbidden per-app Notifications\\Settings\\<AUMID>\\Enabled write -> {}",
                        path.display(),
                        line_idx + 1,
                        line.trim()
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "WPN notification registry safety redline violated: {violations:?}"
    );
}

/// WPN Takeover Gate 2: Single-source `wpndatabase.db` reader — `sqlite3_open_v2` is strictly
/// permitted ONLY inside `crates/shell-app/src/os_services/wpn/wpndb.rs`.
#[test]
fn redline_sqlite3_open_v2_confined_to_wpndb() {
    let crates_dir = workspace_crates_dir();
    let allowed_wpndb = crates_dir
        .join("shell-app")
        .join("src")
        .join("os_services")
        .join("wpn")
        .join("wpndb.rs");
    assert!(
        allowed_wpndb.is_file(),
        "expected single-source wpndb reader at {}",
        allowed_wpndb.display()
    );

    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);
    assert!(!files.is_empty());

    let mut saw_allowed_wpndb = false;
    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        if path == allowed_wpndb {
            if prod.contains("sqlite3_open_v2") {
                saw_allowed_wpndb = true;
            }
            continue;
        }
        if prod.contains("sqlite3_open_v2") {
            violations.push(format!(
                "{} uses sqlite3_open_v2 outside crates/shell-app/src/os_services/wpn/wpndb.rs",
                path.display()
            ));
        }
    }

    assert!(
        saw_allowed_wpndb,
        "expected sqlite3_open_v2 to be present in {}",
        allowed_wpndb.display()
    );
    assert!(
        violations.is_empty(),
        "single-source sqlite3_open_v2 redline violated: {violations:?}"
    );
}

/// WPN Takeover Gate 3: `windows_link::link!` is strictly restricted to the explicit NTDLL
/// exception allowlist (`shell-win32/src/lib.rs`, `shell-app/src/os_services/raii_handles.rs`,
/// and `shell-app/src/os_services/wpn/wnf.rs`).
#[test]
fn redline_windows_link_confined_to_documented_allowlist() {
    let crates_dir = workspace_crates_dir();
    let allowlist = [
        crates_dir.join("shell-win32").join("src").join("lib.rs"),
        crates_dir
            .join("shell-app")
            .join("src")
            .join("os_services")
            .join("raii_handles.rs"),
        crates_dir
            .join("shell-app")
            .join("src")
            .join("os_services")
            .join("wpn")
            .join("wnf.rs"),
    ];
    let wnf_path = &allowlist[2];
    assert!(
        wnf_path.is_file(),
        "expected WNF module at {}",
        wnf_path.display()
    );

    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);
    assert!(!files.is_empty());

    let mut saw_wnf_link = false;
    let mut violations = Vec::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read .rs");
        let prod = strip_comments_and_inline_tests(&content);
        if !prod.contains("windows_link::link!") {
            continue;
        }
        if path == *wnf_path {
            saw_wnf_link = true;
        }
        if !allowlist.contains(&path) {
            violations.push(format!(
                "{} uses windows_link::link! outside the explicit NTDLL allowlist",
                path.display()
            ));
        }
    }

    assert!(
        saw_wnf_link,
        "expected windows_link::link! exception to be used in {}",
        wnf_path.display()
    );
    assert!(
        violations.is_empty(),
        "windows_link::link! allowlist redline violated: {violations:?}"
    );
}

