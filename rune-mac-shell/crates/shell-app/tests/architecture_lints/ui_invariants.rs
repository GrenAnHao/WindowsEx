use crate::*;

/// Gate 16: `apply_bento_card_border` is strictly scoped to Control Center cards
/// (`crates/shell-ui/src/popover/control_center*.rs`).
#[test]
fn redline_bento_card_border_scoped_to_control_center() {
    let crates_dir = workspace_crates_dir();
    let colors_rs = crates_dir.join("shell-ui").join("src").join("colors.rs");
    let lib_rs = crates_dir.join("shell-ui").join("src").join("lib.rs");
    let cc_main = crates_dir.join("shell-ui").join("src").join("popover").join("control_center.rs");
    let cc_sheets = crates_dir
        .join("shell-ui")
        .join("src")
        .join("popover")
        .join("control_center_sheets.rs");

    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);
    let mut violations = Vec::new();
    for path in files {
        if path == colors_rs || path == lib_rs || path == cc_main || path == cc_sheets {
            continue;
        }
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(&path).expect("read production .rs"),
        );
        if prod.contains("apply_bento_card_border") {
            violations.push(format!(
                "{}: apply_bento_card_border is strictly scoped to Control Center modules",
                path.display()
            ));
        }
    }
    assert!(
        violations.is_empty(),
        "Bento card border scope redline violated: {violations:?}"
    );
}

/// Gate 17: DirectComposition / `WS_EX_LAYERED` / `OleInitialize` LIFO teardown / `WM_CAPTURECHANGED`
/// self-capture invariants.
#[test]
fn redline_dcomp_backdrop_and_ole_teardown_invariants() {
    let crates_dir = workspace_crates_dir();

    let backdrop_rs = crates_dir.join("shell-compositor").join("src").join("backdrop.rs");
    let backdrop_prod = strip_comments_and_inline_tests(&fs::read_to_string(&backdrop_rs).expect("backdrop.rs"));
    assert!(
        backdrop_prod.contains("D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT"),
        "backdrop.rs must clamp ColorMatrix output via D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT"
    );

    let style_rs = crates_dir.join("shell-compositor").join("src").join("window_style.rs");
    let style_prod = strip_comments_and_inline_tests(&fs::read_to_string(&style_rs).expect("window_style.rs"));
    for fn_name in ["configure_menubar_overlay_window", "configure_spotlight_window"] {
        let start = style_prod
            .find(fn_name)
            .unwrap_or_else(|| panic!("missing {fn_name} in window_style.rs"));
        let body_end = style_prod[start..].find('}').unwrap_or(style_prod.len() - start);
        let slice = &style_prod[start..start + body_end];
        let args_start = slice
            .find("apply_overlay_styles(")
            .unwrap_or_else(|| panic!("{fn_name} must call apply_overlay_styles"));
        let args_end = slice[args_start..].find(')').expect("args closing paren");
        let args_parts: Vec<&str> = slice[args_start + "apply_overlay_styles(".len()..args_start + args_end]
            .split(',')
            .map(str::trim)
            .collect();
        assert!(
            args_parts.len() >= 4 && args_parts[3] == "false",
            "{fn_name} must pass layered=false to strip WS_EX_LAYERED on HostBackdrop overlays, got {:?}",
            args_parts
        );
    }

    let main_rs = crates_dir.join("shell-app").join("src").join("main.rs");
    let main_prod = strip_comments_and_inline_tests(&fs::read_to_string(&main_rs).expect("main.rs"));
    let ole_pos = main_prod
        .find("OleThreadGuard::init()")
        .expect("OleThreadGuard::init() missing in main.rs");
    let cleanup_pos = main_prod
        .find("release_thread_backdrop_state()")
        .expect("release_thread_backdrop_state() missing in main.rs");
    assert!(
        ole_pos < cleanup_pos,
        "OleThreadGuard::init() must be constructed BEFORE ThreadBackdropCleanupGuard (LIFO drop order)"
    );

    let menu_surface_rs = crates_dir
        .join("shell-compositor")
        .join("src")
        .join("hit_test")
        .join("menu_surface.rs");
    let ms_prod =
        strip_comments_and_inline_tests(&fs::read_to_string(&menu_surface_rs).expect("menu_surface.rs"));
    let cap_pos = ms_prod
        .find("WM_CAPTURECHANGED |")
        .expect("WM_CAPTURECHANGED handler missing in menu_surface.rs");
    let cap_slice = &ms_prod[cap_pos..(cap_pos + 320).min(ms_prod.len())];
    assert!(
        cap_slice.contains("lparam.0 == hwnd.0 as isize"),
        "WM_CAPTURECHANGED must ignore synchronous winit self-capture (lparam.0 == hwnd.0 as isize)"
    );
}

/// Gate 18: OS MTA thread pool (`thread_pool.rs` and `submit_mta` callers) must never initialize
/// STA COM (`COINIT_APARTMENTTHREADED` or `OleInitialize`).
#[test]
fn redline_mta_pool_forbids_sta_com_init() {
    let crates_dir = workspace_crates_dir();
    let pool_rs = crates_dir
        .join("shell-app")
        .join("src")
        .join("os_services")
        .join("thread_pool.rs");
    let pool_prod = strip_comments_and_inline_tests(&fs::read_to_string(&pool_rs).expect("thread_pool.rs"));
    assert!(
        !pool_prod.contains("COINIT_APARTMENTTHREADED") && !pool_prod.contains("OleInitialize"),
        "thread_pool.rs must never initialize STA COM"
    );

    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir, &mut files);
    let mut violations = Vec::new();
    for path in files {
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(&path).expect("read production .rs"),
        );
        if prod.contains("submit_mta")
            && (prod.contains("COINIT_APARTMENTTHREADED") || prod.contains("OleInitialize"))
        {
            violations.push(format!(
                "{}: file mixing submit_mta with STA COM init",
                path.display()
            ));
        }
    }
    assert!(
        violations.is_empty(),
        "MTA pool STA isolation redline violated: {violations:?}"
    );
}

/// Gate 19: Forbid fake zero-blur `y: 1.0` inset top highlights and empty `'○'` radio circles
/// in menu check gutters.
#[test]
fn redline_no_fake_inset_highlight_or_empty_radio_menu_circles() {
    let crates_dir = workspace_crates_dir();
    let mut files = Vec::new();
    collect_prod_rs_files(&crates_dir.join("shell-ui").join("src"), &mut files);
    collect_prod_rs_files(&crates_dir.join("macos-kit").join("src"), &mut files);
    assert!(!files.is_empty());

    let mut violations = Vec::new();
    for path in &files {
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(path).expect("read UI .rs"),
        );
        let mut from = 0usize;
        while let Some(rel) = prod[from..].find("Shadow {") {
            let start = from + rel;
            let end = prod[start..]
                .find('}')
                .map(|off| start + off + 1)
                .unwrap_or(prod.len());
            let block = &prod[start..end];
            if block.contains("inset: true")
                && block.contains("blur: 0.0")
                && block.contains("y: 1.0")
            {
                violations.push(format!(
                    "{}: forbidden zero-blur inset y:1.0 top highlight hack",
                    path.display()
                ));
            }
            from = end;
        }
    }

    for menu_path in [
        crates_dir.join("shell-ui").join("src").join("popover").join("menu.rs"),
        crates_dir.join("macos-kit").join("src").join("overlays").join("menu.rs"),
    ] {
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(&menu_path).expect("read menu.rs"),
        );
        if prod.contains('○') {
            violations.push(format!(
                "{}: menu check gutter must render checkmark or blank, never '○'",
                menu_path.display()
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "UI shadow / menu gutter redline violated: {violations:?}"
    );
}

fn collect_shell_ui_rel(path: &Path, ui_src: &Path) -> String {
    path.strip_prefix(ui_src)
        .expect("under shell-ui/src")
        .to_string_lossy()
        .replace('\\', "/")
}

/// Gate 20 (Post-Ablation Failure-Mode Conversion #1):
/// Ratchet `srgb_rgba(` (outside `colors.rs`) and `Spring::new(` (outside `motion.rs` /
/// `motion_config.rs`) inside `crates/shell-ui/src/` so newly added views or popovers never scatter
/// inline RGBA literals or hardcoded springs (observed in 9/9 ablation Task 1 replicates).
#[test]
fn redline_shell_ui_views_ratchet_inline_srgb_rgba_and_spring_literals() {
    let ui_src = workspace_crates_dir().join("shell-ui").join("src");
    let mut files = Vec::new();
    collect_prod_rs_files(&ui_src, &mut files);
    files.sort();
    assert!(!files.is_empty());

    let srgb_caps: &[(&str, usize)] = &[
        ("apps_launcher.rs", 1),
        ("dock.rs", 21),
        ("menubar.rs", 5),
        ("optical_lab/pipeline.rs", 12),
        ("popover/control_center.rs", 22),
        ("popover/control_center_sheets.rs", 23),
        ("popover/menu.rs", 1),
        ("popover/notification.rs", 7),
        ("popover/render.rs", 3),
        ("popover/window_fan.rs", 7),
        ("toast_banner.rs", 1),
    ];
    let spring_caps: &[(&str, usize)] = &[
        ("apps_launcher.rs", 2),
        ("dock.rs", 1),
        ("popover/control_center.rs", 2),
        ("state/dock.rs", 2),
        ("state/dock_motion.rs", 1),
        ("toast_banner.rs", 1),
    ];

    let mut violations = Vec::new();
    for path in &files {
        let rel = collect_shell_ui_rel(path, &ui_src);
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(path).expect("read shell-ui production .rs"),
        );

        if rel != "colors.rs" {
            let count = prod.matches("srgb_rgba(").count();
            let cap = srgb_caps
                .iter()
                .find(|(k, _)| *k == rel)
                .map_or(0, |(_, v)| *v);
            if count > cap {
                violations.push(format!(
                    "shell-ui/src/{rel}: {count} `srgb_rgba(` calls exceed ratchet ceiling {cap}; centralize in colors.rs"
                ));
            }
        }

        if rel != "motion.rs" && rel != "motion_config.rs" {
            let count = prod.matches("Spring::new(").count();
            let cap = spring_caps
                .iter()
                .find(|(k, _)| *k == rel)
                .map_or(0, |(_, v)| *v);
            if count > cap {
                violations.push(format!(
                    "shell-ui/src/{rel}: {count} `Spring::new(` calls exceed ratchet ceiling {cap}; centralize in motion.rs"
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "shell-ui inline RGBA/Spring ratchet violated: {violations:?}"
    );
}

fn find_non_interactive_popover_hover_statements(rel: &str, prod: &str) -> Vec<String> {
    const INTERACTIVE_MARKERS: &[&str] = &[
        ".hit()",
        ".hit(",
        ".on_press(",
        ".on_click(",
        ".on_down(",
        ".on_up(",
        ".on_right_click(",
        ".on_drag(",
        ".on_hover(",
        ".press(",
        ".press_scale(",
    ];
    let mut bad = Vec::new();
    for stmt in prod.split(';') {
        if !stmt.contains(".hover(") {
            continue;
        }
        let has_interactive = INTERACTIVE_MARKERS.iter().any(|m| stmt.contains(m));
        let is_legacy_notification_card =
            rel == "popover/notification.rs" && stmt.contains("nc-card-") && stmt.contains("body_click_row");
        if !has_interactive && !is_legacy_notification_card {
            let compact: String = stmt.split_whitespace().collect::<Vec<_>>().join(" ");
            let preview: String = compact.chars().take(120).collect();
            bad.push(format!("shell-ui/src/{rel}: non-interactive `.hover(...)` in `{preview}`"));
        }
    }
    bad
}

/// Gate 21 (Post-Ablation Failure-Mode Conversion #2):
/// Any popover element styled with `.hover(...)` in `crates/shell-ui/src/popover/` must declare an
/// interactive hit/press/hover handler so static display rows never show misleading hover states
/// (observed in 4/9 ablation Task 1 replicates).
#[test]
fn redline_popover_hover_elements_must_be_interactive() {
    // Negative self-test: static row with `.hover(...)` and no interaction must fail.
    let bad_sample = r#"let row = el().key("battery-app-row-0").hover(hover_bg).child(text("App"));"#;
    assert!(
        !find_non_interactive_popover_hover_statements("popover/battery.rs", bad_sample).is_empty(),
        "negative self-test failed: static .hover() sample must trigger violation"
    );
    let good_sample = r#"let row = el().key("battery-switch").hover(hover_bg).hit().on_press(|_| {});"#;
    assert!(
        find_non_interactive_popover_hover_statements("popover/battery.rs", good_sample).is_empty(),
        "positive self-test failed: interactive .hover() sample must pass"
    );

    let ui_src = workspace_crates_dir().join("shell-ui").join("src");
    let popover_dir = ui_src.join("popover");
    let mut files = Vec::new();
    collect_prod_rs_files(&popover_dir, &mut files);
    files.sort();
    assert!(!files.is_empty());

    let mut violations = Vec::new();
    for path in &files {
        let rel = collect_shell_ui_rel(path, &ui_src);
        let prod = strip_comments_and_inline_tests(
            &fs::read_to_string(path).expect("read popover production .rs"),
        );
        violations.extend(find_non_interactive_popover_hover_statements(&rel, &prod));
    }

    assert!(
        violations.is_empty(),
        "popover non-interactive .hover(...) redline violated: {violations:?}"
    );
}
