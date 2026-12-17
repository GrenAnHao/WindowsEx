use super::*;

#[test]
fn default_live_args_engage_guard_and_appbar() {
    let cli = ShellCliArgs::parse(Vec::<&str>::new());
    assert!(!cli.hide_desktop_icons);
    assert!(!cli.keep_taskbar);
    assert!(!cli.show_help);
    assert_eq!(cli.launcher_hotkey, "Alt+Space");
    let parsed = cli
        .parsed_launcher_hotkey()
        .expect("default Alt+Space must parse");
    assert_eq!(parsed.label, "Alt+Space");
    assert!(!cli.is_headless());
    assert!(cli.should_engage_explorer_guard());
    assert!(cli.should_register_appbar());
    assert!(cli.rune_args.is_empty());
}

#[test]
fn launcher_hotkey_flag_parses_both_forms_and_validates() {
    let cli1 = ShellCliArgs::parse(["--launcher-hotkey", "Ctrl+Space", "--keep-taskbar"]);
    assert_eq!(cli1.launcher_hotkey, "Ctrl+Space");
    assert!(cli1.keep_taskbar);
    assert!(cli1.rune_args.is_empty());
    let spec1 = cli1.parsed_launcher_hotkey().expect("Ctrl+Space should parse");
    assert_eq!(spec1.label, "Ctrl+Space");

    let cli2 = ShellCliArgs::parse(["--launcher-hotkey=Ctrl+Alt+Space"]);
    assert_eq!(cli2.launcher_hotkey, "Ctrl+Alt+Space");
    let spec2 = cli2
        .parsed_launcher_hotkey()
        .expect("Ctrl+Alt+Space should parse");
    assert_eq!(spec2.label, "Ctrl+Alt+Space");

    let invalid = ShellCliArgs::parse(["--launcher-hotkey=Space"]);
    assert!(invalid.parsed_launcher_hotkey().is_err());
}

#[test]
fn keep_taskbar_and_hide_desktop_icons_parse_cleanly() {
    let cli = ShellCliArgs::parse(["--keep-taskbar"]);
    assert!(cli.keep_taskbar);
    assert!(!cli.hide_desktop_icons);
    assert!(!cli.should_engage_explorer_guard());
    assert!(cli.should_register_appbar());

    let cli2 = ShellCliArgs::parse(["--keep-taskbar", "--hide-desktop-icons"]);
    assert!(cli2.keep_taskbar);
    assert!(cli2.hide_desktop_icons);
    assert!(cli2.should_engage_explorer_guard());
}

#[test]
fn headless_flags_disable_explorer_guard_and_appbar_and_forward_verbatim() {
    let cli = ShellCliArgs::parse([
        "--hide-desktop-icons",
        "--launcher-hotkey",
        "Ctrl+Space",
        "--window",
        "dock",
        "--snap",
        "dock.png",
        "--scale",
        "2",
        "--settle",
        "--theme",
        "dark",
    ]);
    assert!(cli.is_headless());
    assert!(!cli.should_engage_explorer_guard());
    assert!(!cli.should_register_appbar());
    assert_eq!(
        cli.rune_args,
        vec![
            "--window",
            "dock",
            "--snap",
            "dock.png",
            "--scale",
            "2",
            "--settle",
            "--theme",
            "dark"
        ]
    );
}

#[test]
fn list_windows_and_tree_are_detected_as_headless() {
    assert!(ShellCliArgs::parse(["--list-windows"]).is_headless());
    assert!(!ShellCliArgs::parse(["--list-windows"]).list_tray);
    assert!(ShellCliArgs::parse(["--tree", "out.json"]).is_headless());
    assert!(ShellCliArgs::parse(["--snap=out.png"]).is_headless());
    assert!(ShellCliArgs::parse(["--desktop", "bg.png"]).is_headless());
}

#[test]
fn list_tray_is_a_read_only_headless_diagnostic_stripped_from_rune_args() {
    let cli = ShellCliArgs::parse(["--list-tray", "--hide-desktop-icons"]);
    assert!(cli.list_tray);
    assert!(cli.hide_desktop_icons, "other flags still parse");
    assert!(cli.is_headless(), "--list-tray MUST be headless");
    assert!(
        !cli.should_engage_explorer_guard(),
        "--list-tray must never hide the taskbar / desktop icons"
    );
    assert!(
        !cli.should_register_appbar(),
        "--list-tray must never register an AppBar or alter the work area"
    );
    assert!(
        cli.rune_args.is_empty(),
        "--list-tray is consumed by shell-app and never forwarded to Rune"
    );
    assert!(!cli.show_help && !cli.show_version);
    assert!(should_attach_parent_console(["--list-tray"]));
    assert!(!ShellCliArgs::parse(Vec::<&str>::new()).list_tray);
    // Combined with Rune tooling flags it stays headless and forwards those verbatim.
    let combo = ShellCliArgs::parse(["--list-tray", "--window", "menubar", "--snap", "m.png"]);
    assert!(combo.list_tray);
    assert_eq!(combo.rune_args, vec!["--window", "menubar", "--snap", "m.png"]);
}

#[test]
fn requested_size_dip_parses_both_forms() {
    assert_eq!(
        ShellCliArgs::parse(["--size", "1200x128"]).requested_size_dip(),
        Some((1200.0, 128.0))
    );
    assert_eq!(
        ShellCliArgs::parse(["--size=1440X28"]).requested_size_dip(),
        Some((1440.0, 28.0))
    );
    assert_eq!(
        ShellCliArgs::parse(["--window", "dock"]).requested_size_dip(),
        None
    );
}

#[test]
fn lang_flag_parses_both_forms_and_validates() {
    let def = ShellCliArgs::parse(Vec::<&str>::new());
    assert_eq!(def.lang, None);
    assert_eq!(def.parsed_locale(), Ok(None));

    let zh = ShellCliArgs::parse(["--lang", "zh", "--window", "menubar"]);
    assert_eq!(zh.parsed_locale(), Ok(Some(UiLocale::ZhCn)));
    assert_eq!(zh.rune_args, vec!["--window", "menubar"]);

    let en = ShellCliArgs::parse(["--lang=en"]);
    assert_eq!(en.parsed_locale(), Ok(Some(UiLocale::EnUs)));
    assert!(en.rune_args.is_empty());

    let zh_cn = ShellCliArgs::parse(["--lang=zh-CN"]);
    assert_eq!(zh_cn.parsed_locale(), Ok(Some(UiLocale::ZhCn)));

    let en_us = ShellCliArgs::parse(["--lang=en-US"]);
    assert_eq!(en_us.parsed_locale(), Ok(Some(UiLocale::EnUs)));

    let zh_tw_flag = ShellCliArgs::parse(["--lang", "zh-tw"]);
    assert_eq!(zh_tw_flag.parsed_locale(), Ok(Some(UiLocale::ZhTw)));

    let zh_tw = ShellCliArgs::parse(["--lang=zh-TW"]);
    assert_eq!(zh_tw.parsed_locale(), Ok(Some(UiLocale::ZhTw)));

    let zh_hk_flag = ShellCliArgs::parse(["--lang", "zh-hk"]);
    assert_eq!(zh_hk_flag.parsed_locale(), Ok(Some(UiLocale::ZhHk)));

    let zh_hk = ShellCliArgs::parse(["--lang=zh-HK"]);
    assert_eq!(zh_hk.parsed_locale(), Ok(Some(UiLocale::ZhHk)));

    let zh_mo = ShellCliArgs::parse(["--lang=zh-MO"]);
    assert_eq!(zh_mo.parsed_locale(), Ok(Some(UiLocale::ZhHk)));

    let zh_hant_mo = ShellCliArgs::parse(["--lang=zh-Hant-MO"]);
    assert_eq!(zh_hant_mo.parsed_locale(), Ok(Some(UiLocale::ZhHk)));

    let zh_hant_hk = ShellCliArgs::parse(["--lang=zh-Hant-HK"]);
    assert_eq!(zh_hant_hk.parsed_locale(), Ok(Some(UiLocale::ZhHk)));

    let zh_hant = ShellCliArgs::parse(["--lang=zh-Hant"]);
    assert_eq!(zh_hant.parsed_locale(), Ok(Some(UiLocale::ZhTw)));

    let bad = ShellCliArgs::parse(["--lang=fr"]);
    assert!(bad.parsed_locale().is_err());
}

#[test]
fn debug_log_flag_defaults_false_and_strips_from_rune_args() {
    let def = ShellCliArgs::parse(Vec::<&str>::new());
    assert!(!def.debug_log);

    let dbg = ShellCliArgs::parse(["--debug-log", "--keep-taskbar"]);
    assert!(dbg.debug_log);
    assert!(dbg.keep_taskbar);
    assert!(dbg.rune_args.is_empty());

    let soak = ShellCliArgs::parse(["--keep-taskbar", "--no-appbar"]);
    assert!(soak.no_appbar);
    assert!(!soak.is_headless());
    assert!(!soak.should_engage_explorer_guard());
    assert!(!soak.should_register_appbar());
    assert!(soak.rune_args.is_empty());
}

#[test]
fn on_demand_console_attach_detects_cli_and_skips_gui_double_click() {
    // Double-clicking Release `shell-app.exe` (no args or pure GUI options) MUST NOT attach.
    assert!(!should_attach_parent_console(Vec::<&str>::new()));
    assert!(!should_attach_parent_console(["--lang", "zh"]));
    assert!(!should_attach_parent_console(["--keep-taskbar", "--no-appbar"]));
    assert!(!should_attach_parent_console(["--hide-desktop-icons"]));

    // Help, version, diagnostics, and headless tooling flags MUST attach parent console.
    assert!(should_attach_parent_console(["--help"]));
    assert!(should_attach_parent_console(["-h"]));
    assert!(should_attach_parent_console(["--version"]));
    assert!(should_attach_parent_console(["-V"]));
    assert!(should_attach_parent_console(["--snap", "out.png"]));
    assert!(should_attach_parent_console(["--snap=out.png"]));
    assert!(should_attach_parent_console(["--tree", "tree.json"]));
    assert!(should_attach_parent_console(["--list-windows"]));
    assert!(should_attach_parent_console(["--desktop", "bg.png"]));
    assert!(should_attach_parent_console(["--script", "test.rune"]));
    assert!(should_attach_parent_console(["--startup-metrics"]));
    assert!(should_attach_parent_console(["--benchmark-startup"]));
    assert!(should_attach_parent_console(["--benchmark-startup=600"]));
    assert!(should_attach_parent_console(["--debug-log"]));
}

#[test]
fn startup_metrics_benchmark_and_version_flags_parse_cleanly() {
    let ver = ShellCliArgs::parse(["-V"]);
    assert!(ver.show_version);
    assert!(ver.rune_args.is_empty());

    let m = ShellCliArgs::parse(["--startup-metrics", "--keep-taskbar"]);
    assert!(m.startup_metrics);
    assert_eq!(m.benchmark_startup_ms, None);
    assert!(m.rune_args.is_empty());

    let b1 = ShellCliArgs::parse(["--benchmark-startup", "--keep-taskbar", "--no-appbar"]);
    assert!(b1.startup_metrics);
    assert_eq!(b1.benchmark_startup_ms, Some(DEFAULT_BENCHMARK_SETTLE_MS));
    assert!(b1.rune_args.is_empty());

    let b2 = ShellCliArgs::parse(["--benchmark-startup=450"]);
    assert!(b2.startup_metrics);
    assert_eq!(b2.benchmark_startup_ms, Some(450));
    assert!(b2.rune_args.is_empty());
}

#[test]
fn wpn_takeover_flag_respects_no_wpn_takeover_and_all_headless_modes() {
    let live = ShellCliArgs::parse(Vec::<&str>::new());
    assert!(!live.no_wpn_takeover);
    assert!(live.should_enable_wpn_takeover());

    let disabled = ShellCliArgs::parse(["--no-wpn-takeover", "--keep-taskbar"]);
    assert!(disabled.no_wpn_takeover);
    assert!(!disabled.is_headless());
    assert!(!disabled.should_enable_wpn_takeover());
    assert!(
        disabled.rune_args.is_empty(),
        "--no-wpn-takeover must be consumed by shell-app and never forwarded to Rune"
    );

    for headless_args in [
        vec!["--snap", "out.png"],
        vec!["--tree", "out.json"],
        vec!["--list-windows"],
        vec!["--list-tray"],
        vec!["--desktop", "bg.png"],
        vec!["--script", "test.rune"],
    ] {
        let parsed = ShellCliArgs::parse(headless_args.clone());
        assert!(parsed.is_headless(), "expected headless for {headless_args:?}");
        assert!(
            !parsed.should_enable_wpn_takeover(),
            "headless mode {headless_args:?} MUST never enable WPN takeover or banner suppression"
        );
    }
}

#[test]
fn tray_tap_flag_respects_no_tray_tap_and_all_headless_modes() {
    let live = ShellCliArgs::parse(Vec::<&str>::new());
    assert!(!live.no_tray_tap);
    assert!(live.should_enable_tray_tap());

    let disabled = ShellCliArgs::parse(["--no-tray-tap", "--keep-taskbar"]);
    assert!(disabled.no_tray_tap);
    assert!(!disabled.is_headless());
    assert!(!disabled.should_enable_tray_tap());
    assert!(
        disabled.rune_args.is_empty(),
        "--no-tray-tap must be consumed by shell-app and never forwarded to Rune"
    );

    for non_live_args in [
        vec!["--snap", "out.png"],
        vec!["--snap=out.png"],
        vec!["--tree", "out.json"],
        vec!["--list-windows"],
        vec!["--list-tray"],
        vec!["--desktop", "bg.png"],
        vec!["--script", "test.rune"],
        vec!["--trace", "trace.json"],
        vec!["--strip", "strip.png"],
        vec!["--video", "video.mp4"],
        vec!["--html", "out.html"],
        vec!["--first-pixels"],
        vec!["--help"],
        vec!["--version"],
        vec!["--restore"],
    ] {
        let parsed = ShellCliArgs::parse(non_live_args.clone());
        assert!(
            !parsed.should_enable_tray_tap(),
            "non-live/headless mode {non_live_args:?} MUST never enable tray_tap.dll"
        );
    }
}

#[test]
fn restore_flag_is_headless_attaches_console_and_skips_guards() {
    let cli = ShellCliArgs::parse(["--restore"]);
    assert!(cli.restore_desktop);
    assert!(cli.is_headless());
    assert!(!cli.should_engage_explorer_guard());
    assert!(!cli.should_register_appbar());
    assert!(!cli.should_enable_wpn_takeover());
    assert!(!cli.should_enable_tray_tap());
    assert!(should_attach_parent_console(["shell-app.exe", "--restore"]));
    assert!(cli.rune_args.is_empty());
}

#[test]
fn targeted_scene_parses_both_space_and_equals_forms() {
    let cli_sub = ShellCliArgs::parse([
        "--window",
        "popover",
        "--scene",
        "apple-menu-tools",
        "--snap",
        "tools.png",
    ]);
    assert_eq!(cli_sub.targeted_window(), Some("popover"));
    assert_eq!(cli_sub.targeted_scene(), Some("apple-menu-tools"));

    let cli_gal = ShellCliArgs::parse([
        "--window=popover",
        "--scene=widget-gallery-dark",
        "--snap=gal.png",
    ]);
    assert_eq!(cli_gal.targeted_window(), Some("popover"));
    assert_eq!(cli_gal.targeted_scene(), Some("widget-gallery-dark"));
}

#[test]
fn dump_diag_flag_is_headless_read_only_and_attaches_console() {
    let cli = ShellCliArgs::parse(["--dump-diag"]);
    assert!(cli.dump_diag);
    assert!(cli.is_headless());
    assert!(!cli.should_engage_explorer_guard());
    assert!(!cli.should_register_appbar());
    assert!(!cli.should_enable_wpn_takeover());
    assert!(!cli.should_enable_tray_tap());
    assert!(should_attach_parent_console(["shell-app.exe", "--dump-diag"]));
    assert!(cli.rune_args.is_empty());
}
