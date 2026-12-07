use super::*;

fn sample_logo() -> (u32, u32, Vec<u8>) {
    (2, 2, vec![255; 16])
}

#[test]
fn dedup_tier1_merges_by_aumid_case_insensitive_with_desktop_priority() {
    let shortcuts = vec![
        CatalogCandidate {
            id: "start:terminal".into(),
            title: "Windows Terminal".into(),
            subtitle: "Start Menu".into(),
            launch_path: Some(PathBuf::from(r"C:\StartMenu\Terminal.lnk")),
            target_exe: Some(PathBuf::from(r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\wt.exe")),
            arguments: None,
            aumid: Some("microsoft.windowsterminal_8wekyb3d8bbwe!app".into()),
            icon_path: Some(PathBuf::from(r"C:\StartMenu\default.ico")),
            is_desktop_source: false,
        },
        CatalogCandidate {
            id: "desktop:terminal".into(),
            title: "My Custom Terminal".into(),
            subtitle: "Desktop".into(),
            launch_path: Some(PathBuf::from(r"C:\Users\me\Desktop\My Custom Terminal.lnk")),
            target_exe: Some(PathBuf::from(r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\wt.exe")),
            arguments: None,
            aumid: Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into()),
            icon_path: Some(PathBuf::from(r"C:\Icons\custom_term.ico")),
            is_desktop_source: true,
        },
    ];
    let uwp_apps = vec![AppLaunchEntry {
        aumid: "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(),
        display_name: "Terminal".into(),
        description: "Modern Terminal".into(),
        package_family_name: "Microsoft.WindowsTerminal_8wekyb3d8bbwe".into(),
        install_dir: Some(PathBuf::from(
            r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.22",
        )),
        shell_launch_path: PathBuf::from(
            r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
        ),
        logo_rgba: Some(sample_logo()),
    }];

    let merged = deduplicate_app_catalog(shortcuts, uwp_apps);
    assert_eq!(merged.len(), 1, "all 3 terminal entries must collapse to 1");
    let item = &merged[0];
    assert!(item.is_desktop_source);
    assert!(item.is_packaged_uwp);
    assert_eq!(item.title, "My Custom Terminal", "Desktop title must win");
    assert_eq!(
        item.icon_path.as_deref(),
        Some(Path::new(r"C:\Icons\custom_term.ico")),
        "Desktop custom icon must be preserved"
    );
    assert_eq!(
        item.aumid.as_deref(),
        Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")
    );
    assert_eq!(item.logo_rgba, Some(sample_logo()));
}

#[test]
fn dedup_tier2_merges_by_install_dir_and_preserves_distinct_app_id_args() {
    let shortcuts = vec![
        // Shortcut pointing straight into WindowsApps package install dir (without explicit AUMID).
        CatalogCandidate {
            id: "start:photos".into(),
            title: "Photos".into(),
            launch_path: Some(PathBuf::from(r"C:\StartMenu\Photos.lnk")),
            target_exe: Some(PathBuf::from(
                r"C:\Program Files\WindowsApps\Microsoft.Windows.Photos_2025\Photos.exe",
            )),
            arguments: None,
            aumid: None,
            icon_path: None,
            is_desktop_source: false,
            subtitle: String::new(),
        },
        // Two Chromium/Edge PWAs sharing the exact same proxy exe with distinct `--app-id`.
        CatalogCandidate {
            id: "pwa:youtube".into(),
            title: "YouTube".into(),
            launch_path: Some(PathBuf::from(r"C:\StartMenu\YouTube.lnk")),
            target_exe: Some(PathBuf::from(r"C:\Program Files\Chrome\chrome_proxy.exe")),
            arguments: Some("--profile-directory=Default --app-id=agimnkijcaahngcdmfeangaknmldooml".into()),
            aumid: Some("Chrome._crx_agimnkijcaahngcdmfeangaknmldooml".into()),
            icon_path: None,
            is_desktop_source: false,
            subtitle: String::new(),
        },
        CatalogCandidate {
            id: "pwa:gmail".into(),
            title: "Gmail".into(),
            launch_path: Some(PathBuf::from(r"C:\StartMenu\Gmail.lnk")),
            target_exe: Some(PathBuf::from(r"C:\Program Files\Chrome\chrome_proxy.exe")),
            arguments: Some("--profile-directory=Default --app-id=fmgjjmmmlfnkbppncabfkddbjimcfncm".into()),
            aumid: Some("Chrome._crx_fmgjjmmmlfnkbppncabfkddbjimcfncm".into()),
            icon_path: None,
            is_desktop_source: false,
            subtitle: String::new(),
        },
    ];

    let uwp_apps = vec![AppLaunchEntry {
        aumid: "Microsoft.Windows.Photos_8wekyb3d8bbwe!App".into(),
        display_name: "Microsoft Photos".into(),
        description: "Photo viewer".into(),
        package_family_name: "Microsoft.Windows.Photos_8wekyb3d8bbwe".into(),
        install_dir: Some(PathBuf::from(
            r"C:\Program Files\WindowsApps\Microsoft.Windows.Photos_2025\",
        )),
        shell_launch_path: PathBuf::from(
            r"shell:AppsFolder\Microsoft.Windows.Photos_8wekyb3d8bbwe!App",
        ),
        logo_rgba: Some(sample_logo()),
    }];

    let merged = deduplicate_app_catalog(shortcuts, uwp_apps);
    assert_eq!(merged.len(), 3, "Photos merges via install_dir; both PWAs stay distinct");

    let photos = merged
        .iter()
        .find(|e| e.aumid.as_deref() == Some("Microsoft.Windows.Photos_8wekyb3d8bbwe!App"))
        .expect("Photos entry merged");
    assert!(photos.is_packaged_uwp);
    assert_eq!(photos.logo_rgba, Some(sample_logo()));

    assert!(merged.iter().any(|e| e.title == "YouTube"));
    assert!(merged.iter().any(|e| e.title == "Gmail"));
}

#[test]
fn dedup_tier3_merges_by_normalized_display_name_and_appends_unique_uwp() {
    let shortcuts = vec![CatalogCandidate {
        id: "desktop:calc".into(),
        title: "  Calculator  ".into(),
        subtitle: "Desktop".into(),
        launch_path: Some(PathBuf::from(r"C:\Users\me\Desktop\Calculator.lnk")),
        target_exe: Some(PathBuf::from(r"C:\Windows\System32\calc.exe")),
        arguments: None,
        aumid: None,
        icon_path: Some(PathBuf::from(r"C:\Icons\calc_custom.ico")),
        is_desktop_source: true,
    }];
    let uwp_apps = vec![
        AppLaunchEntry {
            aumid: "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into(),
            display_name: "Calculator".into(),
            description: "Calculator app".into(),
            package_family_name: "Microsoft.WindowsCalculator_8wekyb3d8bbwe".into(),
            install_dir: Some(PathBuf::from(r"C:\Program Files\WindowsApps\Calc")),
            shell_launch_path: PathBuf::from(
                r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
            ),
            logo_rgba: Some(sample_logo()),
        },
        AppLaunchEntry {
            aumid: "Microsoft.WindowsStore_8wekyb3d8bbwe!App".into(),
            display_name: "Microsoft Store".into(),
            description: "App Store".into(),
            package_family_name: "Microsoft.WindowsStore_8wekyb3d8bbwe".into(),
            install_dir: Some(PathBuf::from(r"C:\Program Files\WindowsApps\Store")),
            shell_launch_path: PathBuf::from(
                r"shell:AppsFolder\Microsoft.WindowsStore_8wekyb3d8bbwe!App",
            ),
            logo_rgba: None,
        },
    ];

    let merged = deduplicate_app_catalog(shortcuts, uwp_apps);
    assert_eq!(merged.len(), 2);

    let calc = &merged[0];
    assert!(calc.is_desktop_source);
    assert!(calc.is_packaged_uwp);
    assert_eq!(
        calc.aumid.as_deref(),
        Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")
    );
    assert_eq!(
        calc.icon_path.as_deref(),
        Some(Path::new(r"C:\Icons\calc_custom.ico"))
    );
    assert_eq!(calc.logo_rgba, Some(sample_logo()));

    let store = &merged[1];
    assert!(!store.is_desktop_source);
    assert!(store.is_packaged_uwp);
    assert_eq!(store.title, "Microsoft Store");
    assert_eq!(
        store.launch_path.as_deref(),
        Some(Path::new(
            r"shell:AppsFolder\Microsoft.WindowsStore_8wekyb3d8bbwe!App"
        ))
    );
}

#[test]
fn activate_application_rejects_empty_aumid() {
    assert!(activate_application("").is_err());
    assert!(activate_application("   ").is_err());
    assert!(activate_application("shell:AppsFolder\\").is_err());
    // Multi-byte UTF-8 inputs must never panic during prefix stripping.
    assert_eq!(strip_aumid_prefix("a微信应用!App"), Some("a微信应用!App"));
    assert_eq!(
        strip_aumid_prefix(r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
        Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")
    );
}
