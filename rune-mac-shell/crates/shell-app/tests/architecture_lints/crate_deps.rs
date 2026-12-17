use crate::*;

/// Stage 6 Gate 1: Pure UI & design-system crates (`shell-ui`, `macos-kit`, `macos-kit-studio`)
/// must stay 100% free of direct `windows*` dependencies and retain `#![forbid(unsafe_code)]`.
#[test]
fn redline_pure_ui_crates_have_zero_windows_dependencies() {
    let crates_dir = workspace_crates_dir();
    let pure_crates = [
        ("shell-ui", "src/lib.rs"),
        ("macos-kit", "src/lib.rs"),
        ("macos-kit-studio", "src/main.rs"),
        ("shell-widget-ir", "src/lib.rs"),
        ("shell-widgets", "src/lib.rs"),
    ];

    let mut violations = Vec::new();
    for (crate_name, root_rs) in pure_crates {
        let toml_path = crates_dir.join(crate_name).join("Cargo.toml");
        let toml_raw = fs::read_to_string(&toml_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", toml_path.display()));
        let clean_toml = strip_toml_comments(&toml_raw);

        let mut in_deps_section = false;
        for (line_idx, raw_line) in clean_toml.lines().enumerate() {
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
                if dep_name == "windows" || dep_name.starts_with("windows-") {
                    violations.push(format!(
                        "{}:{}: forbidden windows dependency `{dep_name}` in pure UI crate",
                        toml_path.display(),
                        line_idx + 1
                    ));
                }
            }
        }

        let rs_path = crates_dir.join(crate_name).join(root_rs);
        let rs_src = fs::read_to_string(&rs_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", rs_path.display()));
        if !rs_src.contains("#![forbid(unsafe_code)]") {
            violations.push(format!(
                "{}: missing `#![forbid(unsafe_code)]`",
                rs_path.display()
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "pure UI crate isolation redline violated: {violations:?}"
    );
}

/// Stage 6 Gate 2: No `Cargo.toml` in the workspace may depend on competing `windows-rs` UI,
/// windowing, rendering, or animation frameworks.
#[test]
fn redline_workspace_forbids_competing_windows_ui_crates() {
    let crates_dir = workspace_crates_dir();
    let workspace_root = crates_dir.parent().expect("workspace root");

    let mut manifests = vec![workspace_root.join("Cargo.toml")];
    if let Ok(entries) = fs::read_dir(&crates_dir) {
        for entry in entries.flatten() {
            let candidate = entry.path().join("Cargo.toml");
            if candidate.is_file() {
                manifests.push(candidate);
            }
        }
    }
    assert!(
        manifests.len() >= 6,
        "expected root + workspace crate Cargo.toml manifests, found {}",
        manifests.len()
    );

    let forbidden = [
        "windows-window",
        "windows-reactor",
        "windows-canvas",
        "windows-composition",
        "windows-animation",
    ];

    let mut violations = Vec::new();
    for manifest in manifests {
        let raw = fs::read_to_string(&manifest)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", manifest.display()));
        let clean = strip_toml_comments(&raw);
        for (line_idx, line) in clean.lines().enumerate() {
            for crate_name in forbidden {
                if line.contains(crate_name) {
                    violations.push(format!(
                        "{}:{}: forbidden competing windows UI crate `{crate_name}`",
                        manifest.display(),
                        line_idx + 1
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "competing windows-* UI crate redline violated: {violations:?}"
    );
}

/// Gate 15: Workspace `Cargo.toml` alignment — all crate manifests use `windows* = { workspace = true }`,
/// `shell-win32` stays decoupled from WinRT/CoreAudio features, and root `Cargo.toml` enforces
/// `[profile.dev] debug = "line-tables-only"` plus bidirectional `[patch.crates-io]` parity with
/// `vendor/rune` (including empty when `vendor/rune` defines none).
#[test]
fn redline_workspace_windows_version_alignment_and_manifest_hygiene() {
    let crates_dir = workspace_crates_dir();
    let workspace_root = crates_dir.parent().expect("cargo workspace root");
    let mut violations = Vec::new();

    for entry in fs::read_dir(&crates_dir).expect("read crates dir").flatten() {
        let manifest = entry.path().join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let clean = strip_toml_comments(&fs::read_to_string(&manifest).expect("read crate Cargo.toml"));
        for (line_idx, raw_line) in clean.lines().enumerate() {
            let line = raw_line.trim();
            if let Some((key, val)) = line.split_once('=') {
                let dep = key.trim().trim_matches('"').trim_matches('\'');
                if matches!(
                    dep,
                    "windows"
                        | "windows-collections"
                        | "windows-core"
                        | "windows-link"
                        | "windows-registry"
                        | "windows-threading"
                        | "windows-version"
                ) && !val.contains("workspace = true")
                {
                    violations.push(format!(
                        "{}:{}: `{dep}` must use `workspace = true`",
                        manifest.display(),
                        line_idx + 1
                    ));
                }
            }
        }
    }

    let win32_toml =
        strip_toml_comments(&fs::read_to_string(crates_dir.join("shell-win32").join("Cargo.toml")).expect("shell-win32 Cargo.toml"));
    for forbidden_feat in [
        "ApplicationModel",
        "Media_Control",
        "Devices_Radios",
        "Win32_Media_Audio",
        "UI_Notifications",
        "System_WinRT",
    ] {
        if win32_toml.contains(forbidden_feat) {
            violations.push(format!(
                "shell-win32/Cargo.toml must stay decoupled from WinRT/CoreAudio feature `{forbidden_feat}`"
            ));
        }
    }

    let root_toml =
        strip_toml_comments(&fs::read_to_string(workspace_root.join("Cargo.toml")).expect("root Cargo.toml"));
    if !root_toml.contains("debug = \"line-tables-only\"") {
        violations.push("rune-mac-shell/Cargo.toml must keep `debug = \"line-tables-only\"` under [profile.dev]".to_string());
    }

    let vendor_toml = strip_toml_comments(
        &fs::read_to_string(workspace_root.join("vendor").join("rune").join("Cargo.toml"))
            .expect("vendor/rune/Cargo.toml"),
    );
    let parse_patch_keys = |toml_src: &str| -> Vec<String> {
        let mut keys = Vec::new();
        let mut in_patch = false;
        for raw in toml_src.lines() {
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                in_patch = line == "[patch.crates-io]";
                continue;
            }
            if in_patch && let Some((k, _)) = line.split_once('=') {
                keys.push(k.trim().to_string());
            }
        }
        keys
    };
    let vendor_patches = parse_patch_keys(&vendor_toml);
    let root_patches = parse_patch_keys(&root_toml);
    for k in &vendor_patches {
        if !root_patches.contains(k) {
            violations.push(format!(
                "rune-mac-shell/Cargo.toml [patch.crates-io] missing mirrored vendor/rune entry `{k}`"
            ));
        }
    }
    for k in &root_patches {
        if !vendor_patches.contains(k) {
            violations.push(format!(
                "rune-mac-shell/Cargo.toml [patch.crates-io] has stale entry `{k}` absent from vendor/rune"
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "workspace manifest / windows alignment redline violated: {violations:?}"
    );
}

/// Gate 23 (spec `workspace-structure`): CoreAudio volume and brightness actors live only in
/// `crates/shell-app/src/os_services/`, and `shell-win32` never re-enables the WinRT features
/// those services need.
#[test]
fn redline_peripheral_os_services_owned_by_shell_app() {
    let crates_dir = workspace_crates_dir();
    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir.join("shell-win32").join("src"), &mut files);
    assert!(!files.is_empty());

    let mut violations = Vec::new();
    for path in &files {
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(path).expect("read shell-win32 production .rs"),
        );
        for symbol in [
            "IAudioEndpointVolume",
            "audio_actor_thread_loop",
            "ensure_brightness_actor_wake",
        ] {
            if prod.contains(symbol) {
                violations.push(format!(
                    "crates/{}: `{symbol}` belongs in shell-app/src/os_services/",
                    crates_rel(path)
                ));
            }
        }
    }

    let win32_toml = strip_toml_comments(
        &fs::read_to_string(crates_dir.join("shell-win32").join("Cargo.toml"))
            .expect("shell-win32 Cargo.toml"),
    );
    for winrt_feature in [
        "\"Networking_Connectivity\"",
        "\"System_Power\"",
        "\"Management_Deployment\"",
    ] {
        if win32_toml.contains(winrt_feature) {
            violations.push(format!(
                "crates/shell-win32/Cargo.toml must not enable WinRT feature {winrt_feature}"
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "peripheral OS service ownership redline violated: {violations:?}"
    );
}

/// Gate 27: Enforce physical dual-`rune` isolation across `shell-widget-ir`, `shell-widgets`,
/// and `shell-ui`, and forbid OS-escaping modules in `rune-modules`.
#[test]
fn redline_widget_dual_rune_and_sandbox_isolation() {
    let crates_dir = workspace_crates_dir();
    let mut violations = Vec::new();

    let ir_toml = strip_toml_comments(
        &fs::read_to_string(crates_dir.join("shell-widget-ir").join("Cargo.toml"))
            .expect("shell-widget-ir Cargo.toml"),
    );
    for forbidden in ["rune", "rune-script", "tokio", "ureq", "windows"] {
        if ir_toml.contains(forbidden) {
            violations.push(format!(
                "crates/shell-widget-ir/Cargo.toml must stay pure IR without `{forbidden}`"
            ));
        }
    }

    let widgets_toml = strip_toml_comments(
        &fs::read_to_string(crates_dir.join("shell-widgets").join("Cargo.toml"))
            .expect("shell-widgets Cargo.toml"),
    );
    for forbidden in ["tokio", "wgpu", "rquickjs", "openssl-sys", "vendor/rune"] {
        if widgets_toml.contains(forbidden) {
            violations.push(format!(
                "crates/shell-widgets/Cargo.toml must stay isolated from `{forbidden}`"
            ));
        }
    }

    let root_toml = strip_toml_comments(
        &fs::read_to_string(crates_dir.parent().unwrap().join("Cargo.toml"))
            .expect("root Cargo.toml"),
    );
    for line in root_toml.lines() {
        if line.contains("rune-script-modules") {
            for dangerous in ["\"fs\"", "\"process\"", "\"signal\"", "\"tokio\"", "\"http\""] {
                if line.contains(dangerous) {
                    violations.push(format!(
                        "Cargo.toml rune-script-modules must never enable `{dangerous}`"
                    ));
                }
            }
        }
    }

    let ui_toml = strip_toml_comments(
        &fs::read_to_string(crates_dir.join("shell-ui").join("Cargo.toml"))
            .expect("shell-ui Cargo.toml"),
    );
    for forbidden in ["shell-widgets", "rune-script"] {
        if ui_toml.contains(forbidden) {
            violations.push(format!(
                "crates/shell-ui/Cargo.toml must not depend on `{forbidden}`"
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "widget dual-rune / sandbox isolation violated: {violations:?}"
    );
}


