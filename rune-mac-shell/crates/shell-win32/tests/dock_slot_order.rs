//! Integration Tests: Strict macOS Dock Slot Invariance & Launcher/Host Family Unification.
//!
//! Verifies `DockOrderTracker`:
//! 1. Pinned slots `0..pinned.len()` never reorder on launch, focus, Z-order flips, or close.
//! 2. Launcher/alias/versioned executables (`wt.exe` <-> `WindowsTerminal.exe` + AUMID,
//!    `Weixin.exe` <-> `Weixin\4.0.2\Weixin.exe` / `WeChat.exe`, `\\?\` / `\??\` / uppercase paths)
//!    bind in-place into their owning pinned slot.
//! 3. Unpinned running apps always trail behind pinned slots ordered strictly by monotonic
//!    `first_seen_seq` (never real-time `EnumWindows` Z-order), staying constant across Z-order
//!    flips, and closing + reopening an unpinned app assigns it a fresh higher `first_seen_seq`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use shell_win32::{
    DockAppEntry, DockOrderTracker, PinnedShortcut, RunningWindowInfo, best_pinned_match,
    canonical_app_family_stem, extract_squirrel_process_start_arg, pinned_match_score,
    squirrel_stub_matches,
};

fn make_pin(app_id: &str, title: &str, exe_path: &str, lnk_name: &str) -> PinnedShortcut {
    PinnedShortcut {
        app_id: app_id.to_string(),
        title: title.to_string(),
        exe_path: Some(PathBuf::from(exe_path)),
        launch_path: PathBuf::from(format!(
            r"C:\Users\me\AppData\Roaming\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\{lnk_name}.lnk"
        )),
        profile_directory: None,
    }
}

fn make_win(
    hwnd: isize,
    app_id: &str,
    title: &str,
    app_name: &str,
    exe_path: &str,
) -> RunningWindowInfo {
    RunningWindowInfo {
        hwnd,
        app_id: app_id.to_string(),
        window_aumid: None,
        process_aumid: None,
        title: title.to_string(),
        app_name: app_name.to_string(),
        exe_path: Some(PathBuf::from(exe_path)),
        profile_directory: None,
        is_minimized: false,
    }
}

fn slot_ids(entries: &[DockAppEntry]) -> Vec<String> {
    entries.iter().map(|e| e.app_id.clone()).collect()
}

fn assert_pinned_slots_unchanged(entries: &[DockAppEntry], expected_pinned_ids: &[String]) {
    assert!(entries.len() >= expected_pinned_ids.len());
    for (idx, expected_id) in expected_pinned_ids.iter().enumerate() {
        assert_eq!(
            &entries[idx].app_id, expected_id,
            "pinned slot {idx} changed identity"
        );
        assert!(entries[idx].is_pinned, "slot {idx} must remain pinned");
        assert_eq!(
            entries[idx].first_seen_seq, 0,
            "pinned slot {idx} must keep first_seen_seq == 0"
        );
    }
}

#[test]
fn dock_slot_order_invariant_across_launches_zorder_flips_and_reopen() {
    let pinned = vec![
        make_pin(
            "microsoft.windows.explorer",
            "Folder",
            r"C:\Windows\explorer.exe",
            "Folder",
        ),
        make_pin(
            "msedge",
            "Edge",
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            "Edge",
        ),
        make_pin("bulb.app", "Bulb", r"C:\Apps\Bulb\Bulb.exe", "Bulb"),
        make_pin(
            "shield.app",
            "Shield",
            r"C:\Apps\Shield\Shield.exe",
            "Shield",
        ),
        make_pin("grid.app", "Grid", r"C:\Apps\Grid\Grid.exe", "Grid"),
        make_pin("star.app", "Star", r"C:\Apps\Star\Star.exe", "Star"),
        make_pin(
            "sodamusic.app",
            "SodaMusic",
            r"C:\Users\me\AppData\Local\Programs\SodaMusic\SodaMusic.exe",
            "SodaMusic",
        ),
        make_pin(
            r"c:\program files\tencent\weixin\weixin.exe",
            "Weixin",
            r"C:\Program Files\Tencent\Weixin\Weixin.exe",
            "Weixin",
        ),
        make_pin(
            "antigravity.ide",
            "Antigravity",
            r"C:\Users\me\AppData\Local\Programs\Antigravity\Antigravity.exe",
            "Antigravity",
        ),
        make_pin(
            r"c:\users\me\appdata\local\microsoft\windowsapps\wt.exe",
            "Terminal",
            r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\wt.exe",
            "Terminal",
        ),
    ];

    let win_grid = || make_win(1004, "grid.app", "Grid", "Grid", r"C:\Apps\Grid\Grid.exe");
    let win_star = || make_win(1005, "star.app", "Star", "Star", r"C:\Apps\Star\Star.exe");
    let win_app_a = |hwnd| make_win(hwnd, "unpinned.appa", "AppA", "AppA", r"C:\Apps\AppA\AppA.exe");
    let win_app_b = |hwnd| make_win(hwnd, "unpinned.appb", "AppB", "AppB", r"C:\Apps\AppB\AppB.exe");

    let win_terminal = || {
        make_win(
            2009,
            "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
            "PowerShell",
            "Terminal",
            r"\\?\C:\PROGRAM FILES\WINDOWSAPPS\Microsoft.WindowsTerminal_1.21.2911.0_x64__8wekyb3d8bbwe\WindowsTerminal.exe",
        )
    };
    let win_antigravity = || {
        make_win(
            2008,
            "Antigravity.Runtime",
            "Antigravity",
            "Antigravity",
            r"\\?\C:\USERS\ME\APPDATA\LOCAL\PROGRAMS\ANTIGRAVITY\ANTIGRAVITY.EXE",
        )
    };
    let win_weixin_versioned = || {
        make_win(
            2007,
            r"\\?\C:\PROGRAM FILES\TENCENT\WEIXIN\4.0.2\WEIXIN.EXE",
            "Weixin",
            "Weixin",
            r"\\?\C:\PROGRAM FILES\TENCENT\WEIXIN\4.0.2\WEIXIN.EXE",
        )
    };
    let win_wechat_alias = || {
        make_win(
            2017,
            "Tencent.WeChat",
            "WeChat",
            "WeChat",
            r"\\?\C:\Program Files\Tencent\WeChat\WECHAT.EXE",
        )
    };

    let no_flash = HashSet::new();
    let mut tracker = DockOrderTracker::new();

    // Baseline: 10 pinned (`Grid` & `Star` running) + 2 unpinned (`AppA`, `AppB`).
    let initial = tracker.merge(
        &pinned,
        &[win_grid(), win_star(), win_app_a(3001), win_app_b(3002)],
        1004,
        &no_flash,
    );
    assert_eq!(initial.len(), 12);
    let expected_ids = slot_ids(&initial);
    let expected_pinned_ids = expected_ids[..10].to_vec();
    assert_eq!(expected_ids[10], "unpinned.appa");
    assert_eq!(expected_ids[11], "unpinned.appb");
    assert!(initial[4].is_running && initial[4].is_active);
    assert!(initial[5].is_running && !initial[5].is_active);
    assert!(!initial[7].is_running && !initial[8].is_running && !initial[9].is_running);
    let seq_a_initial = initial[10].first_seen_seq;
    let seq_b_initial = initial[11].first_seen_seq;
    assert!(seq_a_initial > 0);
    assert!(seq_b_initial > seq_a_initial);

    // Step 1: Launch Terminal (`WindowsTerminal.exe` + `Microsoft.WindowsTerminal_...`)
    // placed FIRST in `running` Z-order.
    let step1 = tracker.merge(
        &pinned,
        &[
            win_terminal(),
            win_grid(),
            win_star(),
            win_app_a(3001),
            win_app_b(3002),
        ],
        2009,
        &no_flash,
    );
    assert_eq!(slot_ids(&step1), expected_ids);
    assert_pinned_slots_unchanged(&step1, &expected_pinned_ids);
    assert!(step1[9].is_running && step1[9].is_active);
    assert_eq!(step1[9].hwnds, vec![2009]);
    assert!(step1[4].is_running && step1[5].is_running);
    assert!(!step1[7].is_running && !step1[8].is_running);
    assert_eq!(step1[10].first_seen_seq, seq_a_initial);
    assert_eq!(step1[11].first_seen_seq, seq_b_initial);

    // Step 2: Launch & focus Antigravity with EnumWindows-like reversed Z-order
    // `[Antigravity, Terminal, Grid, Star, AppB, AppA]`.
    let step2 = tracker.merge(
        &pinned,
        &[
            win_antigravity(),
            win_terminal(),
            win_grid(),
            win_star(),
            win_app_b(3002),
            win_app_a(3001),
        ],
        2008,
        &no_flash,
    );
    assert_eq!(slot_ids(&step2), expected_ids);
    assert_pinned_slots_unchanged(&step2, &expected_pinned_ids);
    assert!(step2[8].is_running && step2[8].is_active);
    assert_eq!(step2[8].hwnds, vec![2008]);
    assert!(step2[9].is_running && !step2[9].is_active);
    assert_eq!(step2[10].first_seen_seq, seq_a_initial);
    assert_eq!(step2[11].first_seen_seq, seq_b_initial);

    // Step 3a: Launch & focus Weixin via versioned subdir `\\?\...\Weixin\4.0.2\WEIXIN.EXE`.
    let step3a = tracker.merge(
        &pinned,
        &[
            win_weixin_versioned(),
            win_antigravity(),
            win_terminal(),
            win_star(),
            win_app_b(3002),
            win_grid(),
            win_app_a(3001),
        ],
        2007,
        &no_flash,
    );
    assert_eq!(slot_ids(&step3a), expected_ids);
    assert_pinned_slots_unchanged(&step3a, &expected_pinned_ids);
    assert!(step3a[7].is_running && step3a[7].is_active);
    assert_eq!(step3a[7].hwnds, vec![2007]);
    assert!(step3a[8].is_running && !step3a[8].is_active);
    assert!(step3a[9].is_running && !step3a[9].is_active);
    assert_eq!(step3a[10].first_seen_seq, seq_a_initial);
    assert_eq!(step3a[11].first_seen_seq, seq_b_initial);

    // Step 3b: Verify `WeChat.exe` (`\\?\` + uppercase EXE) also binds in-place to slot 7 (`Weixin`).
    let step3b = tracker.merge(
        &pinned,
        &[
            win_wechat_alias(),
            win_antigravity(),
            win_terminal(),
            win_app_b(3002),
            win_grid(),
            win_star(),
            win_app_a(3001),
        ],
        2017,
        &no_flash,
    );
    assert_eq!(slot_ids(&step3b), expected_ids);
    assert!(step3b[7].is_running && step3b[7].is_active);
    assert_eq!(step3b[7].hwnds, vec![2017]);
    assert_eq!(step3b[10].first_seen_seq, seq_a_initial);
    assert_eq!(step3b[11].first_seen_seq, seq_b_initial);

    // Step 4: Switch focus to `AppB` (`AppB` first in Z-order).
    let step4 = tracker.merge(
        &pinned,
        &[
            win_app_b(3002),
            win_weixin_versioned(),
            win_antigravity(),
            win_terminal(),
            win_grid(),
            win_star(),
            win_app_a(3001),
        ],
        3002,
        &no_flash,
    );
    assert_eq!(slot_ids(&step4), expected_ids);
    assert_pinned_slots_unchanged(&step4, &expected_pinned_ids);
    assert!(step4[4].is_running && !step4[4].is_active);
    assert!(step4[5].is_running && !step4[5].is_active);
    assert!(step4[7].is_running && !step4[7].is_active);
    assert!(step4[8].is_running && !step4[8].is_active);
    assert!(step4[9].is_running && !step4[9].is_active);
    assert!(!step4[10].is_active);
    assert!(step4[11].is_active);
    assert_eq!(step4[10].first_seen_seq, seq_a_initial);
    assert_eq!(step4[11].first_seen_seq, seq_b_initial);

    // Step 5: Close `AppA` -> only `AppB` remains unpinned at index 10 with constant `first_seen_seq`.
    let closed_a = tracker.merge(
        &pinned,
        &[
            win_app_b(3002),
            win_weixin_versioned(),
            win_antigravity(),
            win_terminal(),
            win_grid(),
            win_star(),
        ],
        3002,
        &no_flash,
    );
    assert_eq!(closed_a.len(), 11);
    assert_pinned_slots_unchanged(&closed_a, &expected_pinned_ids);
    assert_eq!(closed_a[10].app_id, "unpinned.appb");
    assert_eq!(closed_a[10].first_seen_seq, seq_b_initial);

    // Reopen `AppA` (even placed FIRST in running Z-order): gets a fresh higher `first_seen_seq`
    // and sorts strictly AFTER `AppB`.
    let reopened_a = tracker.merge(
        &pinned,
        &[
            win_app_a(3003),
            win_app_b(3002),
            win_weixin_versioned(),
            win_antigravity(),
            win_terminal(),
            win_grid(),
            win_star(),
        ],
        3003,
        &no_flash,
    );
    assert_eq!(reopened_a.len(), 12);
    assert_pinned_slots_unchanged(&reopened_a, &expected_pinned_ids);
    assert_eq!(reopened_a[10].app_id, "unpinned.appb");
    assert_eq!(reopened_a[10].first_seen_seq, seq_b_initial);
    assert_eq!(reopened_a[11].app_id, "unpinned.appa");
    assert!(
        reopened_a[11].first_seen_seq > seq_b_initial,
        "reopened AppA must receive a fresh higher first_seen_seq ({} > {seq_b_initial})",
        reopened_a[11].first_seen_seq
    );
    assert!(reopened_a[11].is_active);
    assert!(!reopened_a[10].is_active);
}

#[test]
fn launcher_parent_dir_and_nt_prefix_paths_unify_with_pinned_slots() {
    assert_eq!(canonical_app_family_stem("wt.exe"), "windowsterminal");
    assert_eq!(
        canonical_app_family_stem("WindowsTerminal.exe"),
        "windowsterminal"
    );
    assert_eq!(canonical_app_family_stem("Weixin.exe"), "weixin");
    assert_eq!(canonical_app_family_stem("WeChat.exe"), "weixin");

    // Pin uses a launcher EXE in the parent `Weixin/` dir (different exe stem from `Weixin.exe`)
    // and `wt.exe` with `\??\` prefix.
    let pinned = vec![
        make_pin(
            "weixin.launcher",
            "Weixin",
            r"C:\Program Files\Tencent\Weixin\WeixinLauncher.exe",
            "Weixin",
        ),
        make_pin(
            "wt.launcher",
            "Terminal",
            r"\??\C:\Windows\System32\wt.exe",
            "Terminal",
        ),
    ];

    let running = vec![
        // Runtime Weixin runs out of versioned subdir `Weixin\4.0.2\Weixin.exe` with mixed slashes
        // and `\\?\` prefix -> matches slot 0 via shared install parent dir `...\tencent\weixin`.
        make_win(
            4001,
            "",
            "Weixin",
            "Weixin",
            r"\\?\C:/Program Files/Tencent/Weixin/4.0.2/WEIXIN.EXE",
        ),
        // Runtime Windows Terminal runs with AUMID + `WindowsTerminal.exe` -> matches slot 1.
        make_win(
            4002,
            "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
            "Terminal",
            "Terminal",
            r"\\?\C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.21.0.0_x64__8wekyb3d8bbwe\WindowsTerminal.exe",
        ),
    ];

    let mut tracker = DockOrderTracker::new();
    let merged = tracker.merge(&pinned, &running, 4002, &HashSet::new());
    assert_eq!(merged.len(), 2, "must not create duplicate unpinned icons");
    assert!(merged[0].is_pinned && merged[0].is_running && !merged[0].is_active);
    assert_eq!(merged[0].hwnds, vec![4001]);
    assert!(merged[1].is_pinned && merged[1].is_running && merged[1].is_active);
    assert_eq!(merged[1].hwnds, vec![4002]);
}

/// Creates a real `.lnk` file on disk via `IShellLinkW` / `IPersistFile` for end-to-end
/// Squirrel `--processStart` resolution tests.
fn create_test_lnk(lnk_path: &Path, target_exe: &Path, arguments: &str) {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, IPersistFile,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{Interface, PCWSTR};

    struct TestComGuard(bool);
    impl Drop for TestComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    let _com = TestComGuard(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok());
    let to_wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };

    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .expect("create ShellLink COM object");
    let wide_target = to_wide(&target_exe.to_string_lossy());
    let wide_args = to_wide(arguments);
    unsafe {
        link.SetPath(PCWSTR(wide_target.as_ptr()))
            .expect("IShellLinkW::SetPath");
        link.SetArguments(PCWSTR(wide_args.as_ptr()))
            .expect("IShellLinkW::SetArguments");
    }
    let persist: IPersistFile = link.cast().expect("cast IShellLinkW -> IPersistFile");
    let wide_lnk = to_wide(&lnk_path.to_string_lossy());
    unsafe {
        persist
            .Save(PCWSTR(wide_lnk.as_ptr()), true)
            .expect("IPersistFile::Save");
    }
}

#[test]
fn four_tier_scoring_hierarchy_outranks_in_strict_order() {
    let shared_exe = r"C:\Program Files\ChromiumHost\chrome.exe";

    let pin_profile = PinnedShortcut {
        app_id: "chromium.profile.work".into(),
        title: "Chrome Work".into(),
        exe_path: Some(PathBuf::from(shared_exe)),
        launch_path: PathBuf::from(r"C:\FakePins\ChromeWork.lnk"),
        profile_directory: Some("Profile 1".into()),
    };
    let pin_win_aumid = PinnedShortcut {
        app_id: "Chromium.PWA.Calendar".into(),
        title: "Calendar PWA".into(),
        exe_path: Some(PathBuf::from(shared_exe)),
        launch_path: PathBuf::from(r"C:\FakePins\Calendar.lnk"),
        profile_directory: None,
    };
    let pin_proc_aumid = PinnedShortcut {
        app_id: "Chromium.Process.Main".into(),
        title: "Chrome Main".into(),
        exe_path: Some(PathBuf::from(shared_exe)),
        launch_path: PathBuf::from(r"C:\FakePins\ChromeMain.lnk"),
        profile_directory: None,
    };
    let pin_bare_exe = PinnedShortcut {
        app_id: "chromium.generic".into(),
        title: "Chrome Bare".into(),
        exe_path: Some(PathBuf::from(shared_exe)),
        launch_path: PathBuf::from(r"C:\FakePins\ChromeBare.lnk"),
        profile_directory: None,
    };

    // Tier 4: exe + matching non-empty profile_directory outranks Tiers 3, 2, and 1.
    let win_profile = RunningWindowInfo {
        hwnd: 5001,
        app_id: "chromium.pwa.calendar".into(),
        window_aumid: Some("Chromium.PWA.Calendar".into()),
        process_aumid: Some("Chromium.Process.Main".into()),
        title: "Work Browser".into(),
        app_name: "Chrome".into(),
        exe_path: Some(PathBuf::from(shared_exe)),
        profile_directory: Some("profile 1".into()),
        is_minimized: false,
    };
    assert_eq!(pinned_match_score(&pin_profile, &win_profile), 4);
    assert_eq!(pinned_match_score(&pin_win_aumid, &win_profile), 3);
    // Tier 2 must NOT fire when `window_aumid` is `Some(...)`, so `pin_proc_aumid` falls to Tier 1 (exe).
    assert_eq!(pinned_match_score(&pin_proc_aumid, &win_profile), 1);
    assert_eq!(pinned_match_score(&pin_bare_exe, &win_profile), 1);

    let all_pins = vec![
        pin_bare_exe.clone(),
        pin_proc_aumid.clone(),
        pin_win_aumid.clone(),
        pin_profile.clone(),
    ];
    assert_eq!(best_pinned_match(&all_pins, &win_profile), Some(3));

    // Tier 3: Window AUMID outranks Process AUMID and bare exe.
    let win_pwa = RunningWindowInfo {
        hwnd: 5002,
        app_id: "chromium.pwa.calendar".into(),
        window_aumid: Some("chromium.pwa.calendar".into()),
        process_aumid: Some("Chromium.Process.Main".into()),
        title: "Calendar".into(),
        app_name: "Calendar".into(),
        exe_path: Some(PathBuf::from(shared_exe)),
        profile_directory: None,
        is_minimized: false,
    };
    assert_eq!(pinned_match_score(&pin_profile, &win_pwa), 0);
    assert_eq!(pinned_match_score(&pin_win_aumid, &win_pwa), 3);
    assert_eq!(pinned_match_score(&pin_proc_aumid, &win_pwa), 1);
    assert_eq!(pinned_match_score(&pin_bare_exe, &win_pwa), 1);
    assert_eq!(best_pinned_match(&all_pins, &win_pwa), Some(2));

    // Tier 2: Process AUMID (when `window_aumid` is `None`) outranks bare exe.
    let win_proc = RunningWindowInfo {
        hwnd: 5003,
        app_id: "chromium.process.main".into(),
        window_aumid: None,
        process_aumid: Some("CHROMIUM.PROCESS.MAIN".into()),
        title: "Main Browser".into(),
        app_name: "Chrome".into(),
        exe_path: Some(PathBuf::from(shared_exe)),
        profile_directory: None,
        is_minimized: false,
    };
    assert_eq!(pinned_match_score(&pin_profile, &win_proc), 0);
    assert_eq!(pinned_match_score(&pin_win_aumid, &win_proc), 1);
    assert_eq!(pinned_match_score(&pin_proc_aumid, &win_proc), 2);
    assert_eq!(pinned_match_score(&pin_bare_exe, &win_proc), 1);
    assert_eq!(best_pinned_match(&all_pins, &win_proc), Some(1));

    // Critical anti-bleed check: when `window_aumid` is `Some` (unpinned PWA) and `exe_path`
    // differs, `process_aumid` MUST NOT trigger Tier 2.
    let win_unpinned_pwa = RunningWindowInfo {
        hwnd: 5004,
        app_id: "chromium.pwa.unpinned".into(),
        window_aumid: Some("Chromium.PWA.Unpinned".into()),
        process_aumid: Some("Chromium.Process.Main".into()),
        title: "Unpinned PWA".into(),
        app_name: "Unpinned PWA".into(),
        exe_path: Some(PathBuf::from(r"C:\Apps\OtherHost\host.exe")),
        profile_directory: None,
        is_minimized: false,
    };
    assert_eq!(pinned_match_score(&pin_proc_aumid, &win_unpinned_pwa), 0);
    assert_eq!(best_pinned_match(&all_pins, &win_unpinned_pwa), None);

    // End-to-end DockOrderTracker::merge preserves immutable pinned order while assigning each tier.
    let mut tracker = DockOrderTracker::new();
    let merged = tracker.merge(
        &all_pins,
        &[win_profile, win_pwa, win_proc, win_unpinned_pwa],
        5002,
        &HashSet::new(),
    );
    assert_eq!(merged.len(), 5);
    let expected_pinned: Vec<String> = all_pins
        .iter()
        .map(|p| p.app_id.to_ascii_lowercase())
        .collect();
    assert_pinned_slots_unchanged(&merged, &expected_pinned);
    assert!(merged[0].hwnds.is_empty(), "bare pin should remain idle");
    assert_eq!(merged[1].hwnds, vec![5003]);
    assert_eq!(merged[2].hwnds, vec![5002]);
    assert!(merged[2].is_active);
    assert_eq!(merged[3].hwnds, vec![5001]);
    assert!(!merged[4].is_pinned);
    assert_eq!(merged[4].hwnds, vec![5004]);
    assert!(merged[4].first_seen_seq > 0);
}

#[test]
fn multi_profile_chromium_isolates_profiles_and_rejects_empty_profile_tier4() {
    let chrome_x64 = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
    let chrome_x86 = r"C:\Program Files (x86)\Google\Chrome\Application\CHROME.EXE";

    let pin_default = PinnedShortcut {
        app_id: "chrome::profile=default".into(),
        title: "Chrome Personal".into(),
        exe_path: Some(PathBuf::from(chrome_x64)),
        launch_path: PathBuf::from(r"C:\FakePins\ChromeDefault.lnk"),
        profile_directory: Some("Default".into()),
    };
    let pin_work = PinnedShortcut {
        app_id: "chrome::profile=profile 1".into(),
        title: "Chrome Work".into(),
        exe_path: Some(PathBuf::from(chrome_x64)),
        launch_path: PathBuf::from(r"C:\FakePins\ChromeWork.lnk"),
        profile_directory: Some("Profile 1".into()),
    };
    let pins = vec![pin_default.clone(), pin_work.clone()];

    // Matching profile with same exe stem (even from alternate install path) scores 4.
    let win_work = RunningWindowInfo {
        hwnd: 6001,
        app_id: "chrome".into(),
        window_aumid: None,
        process_aumid: None,
        title: "Work".into(),
        app_name: "Chrome".into(),
        exe_path: Some(PathBuf::from(chrome_x86)),
        profile_directory: Some("  profile 1  ".into()),
        is_minimized: false,
    };
    assert_eq!(pinned_match_score(&pin_default, &win_work), 0);
    assert_eq!(pinned_match_score(&pin_work, &win_work), 4);
    assert_eq!(best_pinned_match(&pins, &win_work), Some(1));

    // Unpinned third profile (`Profile 2`) must NOT collapse into either pinned profile slot.
    let win_guest = RunningWindowInfo {
        hwnd: 6002,
        app_id: "chrome".into(),
        window_aumid: None,
        process_aumid: None,
        title: "Guest".into(),
        app_name: "Chrome".into(),
        exe_path: Some(PathBuf::from(chrome_x64)),
        profile_directory: Some("Profile 2".into()),
        is_minimized: false,
    };
    assert_eq!(pinned_match_score(&pin_default, &win_guest), 0);
    assert_eq!(pinned_match_score(&pin_work, &win_guest), 0);
    assert_eq!(best_pinned_match(&pins, &win_guest), None);

    // Empty/whitespace `profile_directory` must NEVER award Tier 4.
    let pin_empty_prof = PinnedShortcut {
        app_id: "chrome.empty".into(),
        title: "Chrome".into(),
        exe_path: Some(PathBuf::from(chrome_x64)),
        launch_path: PathBuf::from(r"C:\FakePins\ChromeEmpty.lnk"),
        profile_directory: Some("   ".into()),
    };
    let win_empty_prof = RunningWindowInfo {
        hwnd: 6003,
        app_id: "chrome".into(),
        window_aumid: None,
        process_aumid: None,
        title: "Chrome".into(),
        app_name: "Chrome".into(),
        exe_path: Some(PathBuf::from(chrome_x64)),
        profile_directory: Some("".into()),
        is_minimized: false,
    };
    assert_eq!(pinned_match_score(&pin_empty_prof, &win_empty_prof), 1);

    // End-to-end merge keeps pinned slots immutable and places `Profile 2` in unpinned zone.
    let mut tracker = DockOrderTracker::new();
    let merged = tracker.merge(&pins, &[win_work, win_guest], 6001, &HashSet::new());
    assert_eq!(merged.len(), 3);
    assert!(merged[0].is_pinned && !merged[0].is_running);
    assert!(merged[1].is_pinned && merged[1].is_running && merged[1].hwnds == vec![6001]);
    assert!(!merged[2].is_pinned && merged[2].is_running && merged[2].hwnds == vec![6002]);
}

#[test]
fn squirrel_update_exe_stub_and_process_start_resolution() {
    // Argument parser unit coverage
    assert_eq!(
        extract_squirrel_process_start_arg("--processStart Discord.exe"),
        Some("discord.exe".to_string())
    );
    assert_eq!(
        extract_squirrel_process_start_arg(r#"--processStart="GitHub Desktop.exe" --process-start-args "--minimized""#),
        Some("github desktop.exe".to_string())
    );
    assert_eq!(
        extract_squirrel_process_start_arg("--foo=1 --PROCESSSTART 'Slack.exe'"),
        Some("slack.exe".to_string())
    );
    assert_eq!(
        extract_squirrel_process_start_arg("--process-start-args Discord.exe"),
        None
    );
    assert_eq!(
        extract_squirrel_process_start_arg("--processStartExtra Discord.exe"),
        None
    );
    assert_eq!(
        extract_squirrel_process_start_arg("--processStart --other-flag"),
        None
    );

    // Direct Squirrel path matcher checks
    let update_exe = Path::new(r"C:\Users\me\AppData\Local\Discord\Update.exe");
    let running_discord =
        Path::new(r"\\?\C:/Users/me/AppData/Local/Discord/app-1.0.9163/DISCORD.EXE");
    let running_other_dir =
        Path::new(r"C:\Users\me\AppData\Local\Slack\app-4.38.125\Slack.exe");
    let running_non_app_dir =
        Path::new(r"C:\Users\me\AppData\Local\Discord\tools\Discord.exe");
    let running_nested =
        Path::new(r"C:\Users\me\AppData\Local\Discord\app-1.0.9163\sub\Discord.exe");

    assert!(squirrel_stub_matches(update_exe, None, running_discord));
    assert!(squirrel_stub_matches(
        update_exe,
        Some("Discord.exe"),
        running_discord
    ));
    assert!(squirrel_stub_matches(
        update_exe,
        Some("Discord"),
        running_discord
    ));
    assert!(!squirrel_stub_matches(
        update_exe,
        Some("Slack.exe"),
        running_discord
    ));
    assert!(!squirrel_stub_matches(update_exe, None, running_other_dir));
    assert!(!squirrel_stub_matches(update_exe, None, running_non_app_dir));
    assert!(!squirrel_stub_matches(update_exe, None, running_nested));
    assert!(!squirrel_stub_matches(
        Path::new(r"C:\Update.exe"),
        None,
        Path::new(r"C:\app-1.0\Foo.exe")
    ));

    // Single Squirrel pin without real `.lnk` on disk matches `D\app-*\*.exe` with score 1.
    let pin_discord = make_pin(
        "com.squirrel.discord.discord",
        "Discord",
        r"C:\Users\me\AppData\Local\Discord\Update.exe",
        "Discord",
    );
    let win_discord = make_win(
        7001,
        r"c:\users\me\appdata\local\discord\app-1.0.9163\discord.exe",
        "Discord",
        "Discord",
        r"\\?\C:\Users\me\AppData\Local\Discord\app-1.0.9163\Discord.exe",
    );
    assert_eq!(pinned_match_score(&pin_discord, &win_discord), 1);

    let mut tracker = DockOrderTracker::new();
    let merged = tracker.merge(&[pin_discord], &[win_discord], 7001, &HashSet::new());
    assert_eq!(merged.len(), 1, "Squirrel app must not spawn duplicate unpinned icon");
    assert!(merged[0].is_pinned && merged[0].is_running && merged[0].is_active);
    assert_eq!(merged[0].hwnds, vec![7001]);

    // End-to-end real `.lnk` test: two Squirrel shortcuts sharing `D\Update.exe` disambiguated
    // cleanly via `--processStart Alpha.exe` vs `--processStart Beta.exe`.
    let tmp_dir = std::env::temp_dir().join(format!(
        "rune-mac-shell-squirrel-lnk-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    let app_root = tmp_dir.join("SharedSuite");
    std::fs::create_dir_all(&app_root).expect("create temp squirrel dir");
    let shared_update = app_root.join("Update.exe");
    std::fs::write(&shared_update, b"").expect("create placeholder Update.exe");

    let alpha_lnk = tmp_dir.join("Alpha.lnk");
    let beta_lnk = tmp_dir.join("Beta.lnk");
    create_test_lnk(&alpha_lnk, &shared_update, r#"--processStart "Alpha.exe""#);
    create_test_lnk(&beta_lnk, &shared_update, r"--processStart=Beta.exe");

    let squirrel_pins = vec![
        PinnedShortcut {
            app_id: "suite.alpha".into(),
            title: "Alpha".into(),
            exe_path: Some(shared_update.clone()),
            launch_path: alpha_lnk,
            profile_directory: None,
        },
        PinnedShortcut {
            app_id: "suite.beta".into(),
            title: "Beta".into(),
            exe_path: Some(shared_update.clone()),
            launch_path: beta_lnk,
            profile_directory: None,
        },
    ];

    let win_alpha = make_win(
        7101,
        "alpha.runtime",
        "Alpha",
        "Alpha",
        &app_root.join("app-2.1.0").join("Alpha.exe").to_string_lossy(),
    );
    let win_beta = make_win(
        7102,
        "beta.runtime",
        "Beta",
        "Beta",
        &app_root.join("app-2.1.0").join("Beta.exe").to_string_lossy(),
    );
    let win_gamma = make_win(
        7103,
        "gamma.runtime",
        "Gamma",
        "Gamma",
        &app_root.join("app-2.1.0").join("Gamma.exe").to_string_lossy(),
    );

    assert_eq!(pinned_match_score(&squirrel_pins[0], &win_alpha), 1);
    assert_eq!(pinned_match_score(&squirrel_pins[1], &win_alpha), 0);
    assert_eq!(pinned_match_score(&squirrel_pins[0], &win_beta), 0);
    assert_eq!(pinned_match_score(&squirrel_pins[1], &win_beta), 1);
    assert_eq!(pinned_match_score(&squirrel_pins[0], &win_gamma), 0);
    assert_eq!(pinned_match_score(&squirrel_pins[1], &win_gamma), 0);

    let mut lnk_tracker = DockOrderTracker::new();
    let merged_lnk = lnk_tracker.merge(
        &squirrel_pins,
        &[win_beta, win_gamma, win_alpha],
        7102,
        &HashSet::new(),
    );
    assert_eq!(merged_lnk.len(), 3);
    assert_eq!(merged_lnk[0].app_id, "suite.alpha");
    assert_eq!(merged_lnk[0].hwnds, vec![7101]);
    assert_eq!(merged_lnk[1].app_id, "suite.beta");
    assert_eq!(merged_lnk[1].hwnds, vec![7102]);
    assert!(merged_lnk[1].is_active);
    assert!(!merged_lnk[2].is_pinned, "unmatched Gamma must land in unpinned zone");
    assert_eq!(merged_lnk[2].hwnds, vec![7103]);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn ambiguous_equal_top_score_ties_reject_merge_into_unpinned_zone() {
    // 1. Tie at Tier 1 (two pins sharing the same executable path, no distinguishing AUMID).
    let shared_exe = r"C:\Apps\SharedTool\Tool.exe";
    let pins_tier1_tie = vec![
        make_pin("tool.pin.a", "Tool A", shared_exe, "ToolA"),
        make_pin("tool.pin.b", "Tool B", shared_exe, "ToolB"),
    ];
    let win_tier1 = make_win(8001, "tool.runtime", "Tool", "Tool", shared_exe);
    assert_eq!(pinned_match_score(&pins_tier1_tie[0], &win_tier1), 1);
    assert_eq!(pinned_match_score(&pins_tier1_tie[1], &win_tier1), 1);
    assert_eq!(best_pinned_match(&pins_tier1_tie, &win_tier1), None);

    let mut tracker = DockOrderTracker::new();
    let merged_t1 = tracker.merge(&pins_tier1_tie, &[win_tier1], 8001, &HashSet::new());
    assert_eq!(merged_t1.len(), 3);
    assert_pinned_slots_unchanged(&merged_t1, &["tool.pin.a".into(), "tool.pin.b".into()]);
    assert!(!merged_t1[0].is_running && !merged_t1[1].is_running);
    assert!(!merged_t1[2].is_pinned && merged_t1[2].is_running && merged_t1[2].is_active);
    assert_eq!(merged_t1[2].hwnds, vec![8001]);
    assert!(merged_t1[2].first_seen_seq > 0);

    // 2. Tie at Tier 1 for two Squirrel Update.exe pins sharing the same directory WITHOUT `--processStart`.
    let squirrel_dir_update = r"C:\Apps\AmbiguousSquirrel\Update.exe";
    let pins_sq_tie = vec![
        make_pin("sq.a", "Sq A", squirrel_dir_update, "SqA"),
        make_pin("sq.b", "Sq B", squirrel_dir_update, "SqB"),
    ];
    let win_sq = make_win(
        8002,
        "sq.runtime",
        "Sq",
        "Sq",
        r"C:\Apps\AmbiguousSquirrel\app-1.0.0\Sq.exe",
    );
    assert_eq!(pinned_match_score(&pins_sq_tie[0], &win_sq), 1);
    assert_eq!(pinned_match_score(&pins_sq_tie[1], &win_sq), 1);
    assert_eq!(best_pinned_match(&pins_sq_tie, &win_sq), None);

    // 3. Tie at Tier 2 (two pins with the same AUMID matching `process_aumid`).
    let pins_tier2_tie = vec![
        make_pin("dup.proc.aumid", "Dup A", r"C:\Apps\A\a.exe", "DupA"),
        make_pin("DUP.PROC.AUMID", "Dup B", r"C:\Apps\B\b.exe", "DupB"),
    ];
    let win_tier2 = RunningWindowInfo {
        hwnd: 8003,
        app_id: "dup.proc.aumid".into(),
        window_aumid: None,
        process_aumid: Some("dup.proc.aumid".into()),
        title: "Dup".into(),
        app_name: "Dup".into(),
        exe_path: Some(PathBuf::from(r"C:\Apps\C\c.exe")),
        profile_directory: None,
        is_minimized: false,
    };
    assert_eq!(pinned_match_score(&pins_tier2_tie[0], &win_tier2), 2);
    assert_eq!(pinned_match_score(&pins_tier2_tie[1], &win_tier2), 2);
    assert_eq!(best_pinned_match(&pins_tier2_tie, &win_tier2), None);

    // 4. Tie at Tier 3 (two pins with the same AUMID matching `window_aumid`).
    let win_tier3 = RunningWindowInfo {
        hwnd: 8004,
        app_id: "dup.proc.aumid".into(),
        window_aumid: Some("dup.proc.aumid".into()),
        process_aumid: None,
        title: "Dup Win".into(),
        app_name: "Dup Win".into(),
        exe_path: Some(PathBuf::from(r"C:\Apps\C\c.exe")),
        profile_directory: None,
        is_minimized: false,
    };
    assert_eq!(pinned_match_score(&pins_tier2_tie[0], &win_tier3), 3);
    assert_eq!(pinned_match_score(&pins_tier2_tie[1], &win_tier3), 3);
    assert_eq!(best_pinned_match(&pins_tier2_tie, &win_tier3), None);

    // 5. Tie at Tier 4 (two duplicate profile pins for same exe + profile).
    let chrome_exe = r"C:\Program Files\Google\Chrome\chrome.exe";
    let pins_tier4_tie = vec![
        PinnedShortcut {
            app_id: "chrome.dup.1".into(),
            title: "Work 1".into(),
            exe_path: Some(PathBuf::from(chrome_exe)),
            launch_path: PathBuf::from(r"C:\FakePins\Work1.lnk"),
            profile_directory: Some("Profile 1".into()),
        },
        PinnedShortcut {
            app_id: "chrome.dup.2".into(),
            title: "Work 2".into(),
            exe_path: Some(PathBuf::from(chrome_exe)),
            launch_path: PathBuf::from(r"C:\FakePins\Work2.lnk"),
            profile_directory: Some("profile 1".into()),
        },
    ];
    let win_tier4 = RunningWindowInfo {
        hwnd: 8005,
        app_id: "chrome".into(),
        window_aumid: None,
        process_aumid: None,
        title: "Work".into(),
        app_name: "Chrome".into(),
        exe_path: Some(PathBuf::from(chrome_exe)),
        profile_directory: Some("Profile 1".into()),
        is_minimized: false,
    };
    assert_eq!(pinned_match_score(&pins_tier4_tie[0], &win_tier4), 4);
    assert_eq!(pinned_match_score(&pins_tier4_tie[1], &win_tier4), 4);
    assert_eq!(best_pinned_match(&pins_tier4_tie, &win_tier4), None);

    // 6. Lower-tier tie MUST NOT block a unique higher-tier winner.
    let pins_unique_top = vec![
        make_pin("tool.pin.a", "Tool A", shared_exe, "ToolA"),
        make_pin("tool.pin.winner", "Tool Winner", shared_exe, "ToolWinner"),
        make_pin("tool.pin.b", "Tool B", shared_exe, "ToolB"),
    ];
    let win_unique_top = RunningWindowInfo {
        hwnd: 8006,
        app_id: "tool.pin.winner".into(),
        window_aumid: Some("TOOL.PIN.WINNER".into()),
        process_aumid: None,
        title: "Winner".into(),
        app_name: "Winner".into(),
        exe_path: Some(PathBuf::from(shared_exe)),
        profile_directory: None,
        is_minimized: false,
    };
    assert_eq!(pinned_match_score(&pins_unique_top[0], &win_unique_top), 1);
    assert_eq!(pinned_match_score(&pins_unique_top[1], &win_unique_top), 3);
    assert_eq!(pinned_match_score(&pins_unique_top[2], &win_unique_top), 1);
    assert_eq!(best_pinned_match(&pins_unique_top, &win_unique_top), Some(1));
}
