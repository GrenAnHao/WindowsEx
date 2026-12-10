use super::*;

#[test]
fn fuzzy_score_ranks_exact_prefix_substring_acronym_and_rejects_mismatch() {
    let exact = fuzzy_score("chrome", "Chrome").expect("exact should match");
    let prefix = fuzzy_score("chr", "Chrome").expect("prefix should match");
    let substr = fuzzy_score("rom", "Chrome").expect("substring should match");
    assert!(exact > prefix);
    assert!(prefix > substr);

    // Acronym & CamelCase matching
    let acronym = fuzzy_score("vsc", "Visual Studio Code").expect("acronym should match");
    let loose = fuzzy_score("vsc", "Very Slow Computerized").expect("subseq should match");
    assert!(acronym >= loose);
    assert!(fuzzy_score("erb", "Empty Recycle Bin").is_some());
    assert!(fuzzy_score("tm", "Task Manager").is_some());
    assert!(fuzzy_score("od", "OneDrive").is_some());

    // Chinese exact + Pinyin initial acronym matching
    assert!(fuzzy_score("微信", "微信").is_some());
    assert!(fuzzy_score("wx", "微信").is_some());
    assert!(fuzzy_score("txhy", "腾讯会议").is_some());
    assert!(fuzzy_score("jsq", "计算器").is_some());
    assert!(fuzzy_score("wyyyy", "网易云音乐").is_some());
    assert!(fuzzy_score("rwglq", "任务管理器").is_some());
    assert!(fuzzy_score("jsb", "记事本").is_some());

    // Non-match
    assert!(fuzzy_score("zzz", "Chrome").is_none());
    assert!(fuzzy_score("xyz", "").is_none());
}

#[test]
fn calculator_evaluates_precedence_parens_unary_power_and_rejects_noise() {
    assert_eq!(evaluate_calculator("128 * 4.5").as_deref(), Some("576"));
    assert_eq!(evaluate_calculator("2 + 3 * 4").as_deref(), Some("14"));
    assert_eq!(evaluate_calculator("(2 + 3) * 4").as_deref(), Some("20"));
    assert_eq!(evaluate_calculator("-5 + 12").as_deref(), Some("7"));
    assert_eq!(evaluate_calculator("10 / 4").as_deref(), Some("2.5"));
    assert_eq!(evaluate_calculator("17 % 5").as_deref(), Some("2"));
    assert_eq!(evaluate_calculator("2 ^ 3 ^ 2").as_deref(), Some("512"));
    assert_eq!(evaluate_calculator("(-2) ^ 2").as_deref(), Some("4"));
    assert_eq!(evaluate_calculator("-2 ^ 2").as_deref(), Some("-4"));
    assert_eq!(evaluate_calculator("2 ^ -1").as_deref(), Some("0.5"));

    // Plain numbers, division by zero, and non-math text must return None
    assert_eq!(evaluate_calculator("2026"), None);
    assert_eq!(evaluate_calculator("10 / 0"), None);
    assert_eq!(evaluate_calculator("10 % 0"), None);
    assert_eq!(evaluate_calculator("chrome"), None);
    assert_eq!(evaluate_calculator("(1 + 2"), None);
}

#[test]
fn spotlight_search_merges_calculator_windows_apps_and_commands() {
    let apps = vec![SpotlightEntry {
        id: "app:vscode".into(),
        title: "Visual Studio Code".into(),
        subtitle: "Application — Code.exe".into(),
        kind: SpotlightItemKind::Application,
        category: AppCategory::Developer,
        launch_path: Some(PathBuf::from(r"C:\VSCode\Code.exe")),
        hwnd: None,
        command_id: None,
        icon_path: None,
        aumid: None,
    }];
    let windows = vec![RunningWindowInfo {
        hwnd: 777,
        app_id: "code".into(),
        window_aumid: None,
        process_aumid: None,
        title: "main.rs - Visual Studio Code".into(),
        app_name: "Visual Studio Code".into(),
        exe_path: Some(PathBuf::from(r"C:\VSCode\Code.exe")),
        profile_directory: None,
        is_minimized: false,
    }];

    // Calculator ranks #1
    let calc_res = rank_spotlight_results("128 * 4.5", &apps, &windows, 8);
    assert_eq!(calc_res[0].kind, SpotlightItemKind::Calculator);
    assert_eq!(calc_res[0].title, "= 576");
    assert_eq!(calc_res[0].command_id.as_deref(), Some("576"));

    // Fuzzy query matches both open window and indexed app
    let vsc_res = rank_spotlight_results("vsc", &apps, &windows, 8);
    assert!(vsc_res.iter().any(|e| e.kind == SpotlightItemKind::OpenWindow));
    assert!(vsc_res.iter().any(|e| e.kind == SpotlightItemKind::Application));

    // Built-in commands match cleanly
    let cmd_res = rank_spotlight_results("empty recycle", &apps, &windows, 8);
    assert_eq!(cmd_res[0].kind, SpotlightItemKind::Command);
    assert_eq!(cmd_res[0].command_id.as_deref(), Some(CMD_EMPTY_RECYCLE_BIN));
}

#[test]
fn bilingual_spotlight_commands_match_chinese_and_english_queries() {
    let zh_cmds = builtin_commands_localized(true);
    let en_cmds = builtin_commands_localized(false);
    assert_eq!(zh_cmds.len(), 8);
    assert_eq!(en_cmds.len(), 8);
    assert!(zh_cmds.iter().any(|c| c.command_id.as_deref() == Some(CMD_TOGGLE_LANGUAGE)));

    let cases = [
        ("锁屏", "lock", CMD_LOCK_SCREEN),
        ("睡眠", "sleep", CMD_SLEEP),
        ("清空废纸篓", "empty trash", CMD_EMPTY_RECYCLE_BIN),
        ("设置", "settings", CMD_SYSTEM_SETTINGS),
        ("任务管理器", "task manager", CMD_TASK_MANAGER),
        ("自动隐藏", "auto-hide", CMD_TOGGLE_DOCK_AUTOHIDE),
        ("语言", "language", CMD_TOGGLE_LANGUAGE),
        ("退出", "quit", CMD_QUIT_SHELL),
    ];

    for is_zh in [true, false] {
        for &(zh_q, en_q, expected_cmd) in &cases {
            let res_zh = rank_spotlight_results_localized(zh_q, &[], &[], 8, is_zh);
            assert!(
                !res_zh.is_empty(),
                "Chinese query '{zh_q}' should match under is_zh={is_zh}"
            );
            assert_eq!(
                res_zh[0].command_id.as_deref(),
                Some(expected_cmd),
                "Chinese query '{zh_q}' top hit mismatch under is_zh={is_zh}"
            );

            let res_en = rank_spotlight_results_localized(en_q, &[], &[], 8, is_zh);
            assert!(
                !res_en.is_empty(),
                "English query '{en_q}' should match under is_zh={is_zh}"
            );
            assert_eq!(
                res_en[0].command_id.as_deref(),
                Some(expected_cmd),
                "English query '{en_q}' top hit mismatch under is_zh={is_zh}"
            );
        }
    }
}

#[test]
fn app_category_classification_and_apps_launcher_pinyin_search() {
    assert_eq!(
        classify_app_category(
            Some(Path::new(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Visual Studio Code\Visual Studio Code.lnk")),
            "Visual Studio Code",
            Some(Path::new(r"C:\Apps\VSCode\Code.exe")),
        ),
        AppCategory::Developer
    );
    assert_eq!(
        classify_app_category(None, "微信", Some(Path::new(r"C:\Tencent\Weixin\Weixin.exe"))),
        AppCategory::Social
    );
    assert_eq!(
        classify_app_category(None, "Steam", Some(Path::new(r"C:\Steam\steam.exe"))),
        AppCategory::Games
    );
    assert_eq!(
        classify_app_category(None, "网易云音乐", None),
        AppCategory::Media
    );
    assert_eq!(
        classify_app_category(None, "Google Chrome", Some(Path::new(r"C:\Chrome\chrome.exe"))),
        AppCategory::Productivity
    );
    assert_eq!(
        classify_app_category(
            Some(Path::new(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Administrative Tools\Services.lnk")),
            "Services",
            None,
        ),
        AppCategory::System
    );
    assert_eq!(
        classify_app_category(None, "计算器", Some(Path::new(r"C:\Windows\System32\calc.exe"))),
        AppCategory::Utilities
    );

    let mk_app = |id: &str, title: &str, exe: &str| {
        let exe_pb = PathBuf::from(exe);
        let cat = classify_app_category(None, title, Some(&exe_pb));
        SpotlightEntry {
            id: id.into(),
            title: title.into(),
            subtitle: format!("Application — {}", exe_pb.file_name().unwrap().to_string_lossy()),
            kind: SpotlightItemKind::Application,
            category: cat,
            launch_path: Some(exe_pb.clone()),
            hwnd: None,
            command_id: None,
            icon_path: Some(exe_pb),
            aumid: None,
        }
    };

    let indexer = SpotlightIndexer::with_preloaded_apps(vec![
        mk_app("app:wx", "微信", r"C:\Apps\Weixin.exe"),
        mk_app("app:vscode", "Visual Studio Code", r"C:\Apps\Code.exe"),
        mk_app("app:calc", "计算器", r"C:\Windows\calc.exe"),
        mk_app("app:steam", "Steam", r"C:\Apps\steam.exe"),
    ]);

    // Snapshot returns all 4 sorted deterministically with zero disk I/O.
    let snap = indexer.list_apps_snapshot();
    assert_eq!(snap.len(), 4);

    // Category filtering narrows strictly to matching category.
    let dev_only = indexer.search_apps_localized("", AppCategory::Developer, false);
    assert_eq!(dev_only.len(), 1);
    assert_eq!(dev_only[0].id, "app:vscode");

    // Pinyin initials search ("wx" -> 微信, "jsq" -> 计算器) and fuzzy English ("vsc").
    let wx_hits = indexer.search_apps_localized("wx", AppCategory::All, true);
    assert_eq!(wx_hits.len(), 1);
    assert_eq!(wx_hits[0].id, "app:wx");

    let jsq_hits = indexer.search_apps_localized("jsq", AppCategory::All, true);
    assert_eq!(jsq_hits.len(), 1);
    assert_eq!(jsq_hits[0].id, "app:calc");

    let vsc_hits = indexer.search_apps_localized("vsc", AppCategory::All, false);
    assert_eq!(vsc_hits.len(), 1);
    assert_eq!(vsc_hits[0].id, "app:vscode");

    // Category filter + query intersection respects explicit category.
    assert!(indexer.search_apps_localized("wx", AppCategory::Games, true).is_empty());
    assert_eq!(indexer.search_apps_localized("wx", AppCategory::Social, true).len(), 1);
}

#[test]
fn launcher_catalog_scans_only_programdata_root_and_excludes_uninstallers_and_urls() {
    let base = std::env::temp_dir().join(format!(
        "rune_launcher_root_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let pd_root = base.join("programdata_programs");
    let pd_sub = pd_root.join("WeChat");
    let desktop_root = base.join("desktop");
    std::fs::create_dir_all(&pd_sub).expect("create pd_sub");
    std::fs::create_dir_all(&desktop_root).expect("create desktop_root");

    // ProgramData shortcuts: 2 real apps, 2 uninstallers, 1 web `.url` doc, 1 duplicate title.
    std::fs::write(pd_root.join("Argus.lnk"), b"stub").unwrap();
    std::fs::write(pd_sub.join("微信.lnk"), b"stub").unwrap();
    std::fs::write(pd_sub.join("卸载微信.lnk"), b"stub").unwrap();
    std::fs::write(pd_root.join("Uninstall Demo.lnk"), b"stub").unwrap();
    std::fs::write(pd_root.join("Online Docs.url"), b"[InternetShortcut]\nURL=https://example.com\n").unwrap();
    std::fs::write(pd_sub.join("Argus.lnk"), b"stub").unwrap();
    // Desktop-only shortcut must appear in Spotlight (`list_apps_snapshot`) but NOT Apps Launcher!
    std::fs::write(desktop_root.join("DesktopOnlyGame.lnk"), b"stub").unwrap();

    let indexer = SpotlightIndexer::start_with_launcher_roots(
        vec![pd_root.clone(), desktop_root.clone()],
        vec![pd_root.clone()],
    );
    for _ in 0..100 {
        if indexer.is_ready() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(indexer.is_ready(), "indexer finished scanning");

    let launcher_titles: Vec<String> = indexer
        .list_launcher_apps_snapshot()
        .into_iter()
        .map(|e| e.title)
        .collect();
    assert_eq!(
        launcher_titles,
        vec!["Argus".to_string(), "微信".to_string()],
        "Apps Launcher must only include deduplicated non-uninstaller .lnk items under ProgramData Programs"
    );

    let spotlight_titles: Vec<String> = indexer
        .list_apps_snapshot()
        .into_iter()
        .map(|e| e.title)
        .collect();
    assert!(
        spotlight_titles.iter().any(|t| t == "DesktopOnlyGame"),
        "Spotlight search must keep scanning Desktop shortcuts"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn deferred_indexer_does_not_scan_before_trigger_and_serves_commands_gracefully() {
    const {
        assert!(DEFAULT_SPOTLIGHT_SCAN_DELAY_MS >= 300);
    }

    let base = std::env::temp_dir().join(format!(
        "rune_deferred_indexer_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("create deferred test dir");
    std::fs::write(base.join("DeferredApp.lnk"), b"stub").unwrap();

    let indexer =
        SpotlightIndexer::new_deferred_with_launcher_roots(vec![base.clone()], vec![base.clone()]);

    // Must NOT scan or populate anything before trigger_scan_after is called.
    std::thread::sleep(Duration::from_millis(60));
    assert!(!indexer.has_scan_started(), "deferred indexer must not scan before trigger");
    assert!(!indexer.is_ready());
    assert_eq!(indexer.app_count(), 0);
    assert!(indexer.list_apps_snapshot().is_empty());
    assert!(indexer.list_launcher_apps_snapshot().is_empty());

    // Queries before scan completes must return built-in commands & calculator cleanly.
    let calc = indexer.search("12 + 30", &[], 8);
    assert_eq!(calc[0].kind, SpotlightItemKind::Calculator);
    assert_eq!(calc[0].title, "= 42");
    let cmds = indexer.search("lock", &[], 8);
    assert!(cmds.iter().any(|e| e.command_id.as_deref() == Some(CMD_LOCK_SCREEN)));

    // Trigger delayed scan (calling twice verifies idempotency).
    indexer.trigger_scan_after(Duration::from_millis(120));
    indexer.trigger_scan_after(Duration::from_millis(120));

    // Immediately after scheduling (well before 120ms), scan must still not have started.
    std::thread::sleep(Duration::from_millis(25));
    assert!(
        !indexer.has_scan_started(),
        "delayed scan must wait for delay duration before starting"
    );

    // After delay elapses, scan runs and discovers DeferredApp.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !indexer.is_ready() {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(indexer.has_scan_started());
    assert!(indexer.is_ready());
    assert!(
        indexer
            .list_launcher_apps_snapshot()
            .iter()
            .any(|e| e.title == "DeferredApp")
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn deferred_indexer_ensure_scan_started_wakes_delayed_timer_early() {
    let base = std::env::temp_dir().join(format!(
        "rune_deferred_wake_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("create wake test dir");
    std::fs::write(base.join("QuickWakeApp.lnk"), b"stub").unwrap();

    let indexer = SpotlightIndexer::start_delayed_with_launcher_roots(
        vec![base.clone()],
        vec![base.clone()],
        Duration::from_secs(30),
    );
    std::thread::sleep(Duration::from_millis(25));
    assert!(!indexer.has_scan_started());

    let t0 = Instant::now();
    indexer.ensure_scan_started();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !indexer.is_ready() {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(indexer.is_ready());
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "ensure_scan_started must wake delayed timer immediately instead of waiting 30s"
    );
    assert!(
        indexer
            .list_apps_snapshot()
            .iter()
            .any(|e| e.title == "QuickWakeApp")
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn zh_tw_spotlight_commands_and_ranking() {
    use crate::window_tracker::SystemLocale;

    let cmds = builtin_commands_for_locale(SystemLocale::ZhTw);
    assert!(
        cmds.iter()
            .any(|e| e.command_id.as_deref() == Some(CMD_EMPTY_RECYCLE_BIN) && e.title == "清空垃圾桶")
    );
    assert!(
        cmds.iter()
            .any(|e| e.command_id.as_deref() == Some(CMD_TASK_MANAGER) && e.title == "工作管理員")
    );
    assert!(
        cmds.iter()
            .any(|e| e.command_id.as_deref() == Some(CMD_SYSTEM_SETTINGS) && e.title == "系統設定")
    );

    let indexer = SpotlightIndexer::with_preloaded_apps(Vec::new());
    indexer.set_locale(SystemLocale::ZhTw);
    assert_eq!(indexer.locale(), SystemLocale::ZhTw);
    assert!(indexer.locale_is_zh());

    let calc = indexer.search("1 + 1", &[], 4);
    assert!(calc[0].subtitle.starts_with("計算機"));

    let hits = indexer.search("工作管理員", &[], 6);
    assert!(hits.iter().any(|e| e.command_id.as_deref() == Some(CMD_TASK_MANAGER)));

    let hk_cmds = builtin_commands_for_locale(SystemLocale::ZhHk);
    assert!(
        hk_cmds
            .iter()
            .any(|e| e.command_id.as_deref() == Some(CMD_EMPTY_RECYCLE_BIN) && e.title == "清空廢紙簍")
    );
    indexer.set_locale(SystemLocale::ZhHk);
    assert_eq!(indexer.locale(), SystemLocale::ZhHk);
    let hk_calc = indexer.search("1 + 1", &[], 4);
    assert!(hk_calc[0].subtitle.starts_with("計數機"));
    let hk_trash = indexer.search("廢紙簍", &[], 6);
    assert!(hk_trash.iter().any(|e| e.command_id.as_deref() == Some(CMD_EMPTY_RECYCLE_BIN)));
}
