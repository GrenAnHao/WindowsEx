#[test]
fn internal_get_window_text_reads_live_caption_without_sendmessage_hang() {
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let titled = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("RuneNonBlockingCaptionTest"),
            WS_POPUP,
            -32000,
            -32000,
            16,
            16,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW titled dummy")
    };
    let empty = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            -32000,
            -32000,
            16,
            16,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("CreateWindowExW empty dummy")
    };

    assert_eq!(
        read_window_title_nonblocking(titled),
        "RuneNonBlockingCaptionTest"
    );
    assert!(has_window_title_nonblocking(titled));
    assert_eq!(read_window_title_nonblocking(empty), "");
    assert!(!has_window_title_nonblocking(empty));
    assert!(!is_manageable_foreground_window(titled.0 as isize));

    unsafe {
        let _ = DestroyWindow(titled);
        let _ = DestroyWindow(empty);
    }
}

#[test]
fn protected_windows_apps_package_path_distinguishes_package_root_from_execution_aliases() {
    assert!(is_protected_windows_apps_package_path(Path::new(
        r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.22.10731.0_x64__8wekyb3d8bbwe\WindowsTerminal.exe"
    )));
    assert!(is_protected_windows_apps_package_path(Path::new(
        r"\\?\C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.22.10731.0_x64__8wekyb3d8bbwe\WindowsTerminal.exe"
    )));
    assert!(is_protected_windows_apps_package_path(Path::new(
        r"D:\WindowsApps\Microsoft.WindowsCalculator_11.2405.2.0_x64__8wekyb3d8bbwe\CalculatorApp.exe"
    )));
    assert!(!is_protected_windows_apps_package_path(Path::new(
        r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\wt.exe"
    )));
    assert!(!is_protected_windows_apps_package_path(Path::new(
        r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\Microsoft.WindowsTerminal_8wekyb3d8bbwe\wt.exe"
    )));
    assert!(!is_protected_windows_apps_package_path(Path::new(
        r"C:\Windows\System32\notepad.exe"
    )));
    assert!(!is_protected_windows_apps_package_path(Path::new(
        r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"
    )));
}

#[test]
fn is_packaged_msix_aumid_and_safe_dock_launch_path_redirect_windowsapps_to_appsfolder() {
    assert!(is_packaged_msix_aumid("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"));
    assert!(is_packaged_msix_aumid("aumid:Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"));
    assert!(is_packaged_msix_aumid(
        r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"
    ));
    assert!(!is_packaged_msix_aumid("中文路径测试目录示例/app.exe"));
    assert!(!is_packaged_msix_aumid(r"C:\Windows\explorer.exe"));
    assert!(!is_packaged_msix_aumid("Microsoft.VisualStudioCode"));

    let protected = Path::new(
        r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.22.10731.0_x64__8wekyb3d8bbwe\WindowsTerminal.exe",
    );
    assert_eq!(
        safe_dock_launch_path(
            "microsoft.windowsterminal_8wekyb3d8bbwe!app",
            Some(protected),
            Some(protected),
        ),
        Some(PathBuf::from(
            r"shell:AppsFolder\microsoft.windowsterminal_8wekyb3d8bbwe!app"
        ))
    );
    let alias = Path::new(r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\wt.exe");
    assert_eq!(
        safe_dock_launch_path(
            "microsoft.windowsterminal_8wekyb3d8bbwe!app",
            Some(protected),
            Some(alias),
        ),
        Some(alias.to_path_buf())
    );
    let frame_host = Path::new(r"C:\Windows\System32\ApplicationFrameHost.exe");
    assert_eq!(
        safe_dock_launch_path(
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
            Some(frame_host),
            Some(frame_host),
        ),
        Some(PathBuf::from(
            r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
        ))
    );
}

#[test]
fn explorer_friendly_name_uses_native_os_name_never_finder() {
    let native = native_file_explorer_name();
    assert!(!native.trim().is_empty());
    assert!(!native.eq_ignore_ascii_case("finder"));
    assert_eq!(
        enumerate::friendly_app_name(Some(Path::new(r"C:\Windows\explorer.exe")), ""),
        native
    );
    assert_eq!(enumerate::friendly_app_name(None, ""), "");
    assert_eq!(
        normalize_explorer_display_title(
            "Finder",
            r"c:\windows\explorer.exe",
            Some(Path::new(r"C:\Windows\explorer.exe")),
            None,
        ),
        native
    );
    assert_eq!(
        normalize_explorer_display_title("finder", "Microsoft.Windows.Explorer", None, None),
        native
    );
    assert_eq!(
        normalize_explorer_display_title(
            "My Explorer Pin",
            r"c:\windows\explorer.exe",
            Some(Path::new(r"C:\Windows\explorer.exe")),
            None,
        ),
        "My Explorer Pin"
    );
    assert_eq!(
        normalize_explorer_display_title(
            "Finder",
            "com.example.finder",
            Some(Path::new(r"C:\Apps\finder.exe")),
            None,
        ),
        "Finder"
    );
}

#[test]
fn resolve_app_family_stem_unifies_qq_aliases_and_skips_generic_wrappers() {
    assert_eq!(
        resolve_app_family_stem(
            Some(Path::new(r"C:\Program Files (x86)\Tencent\QQ\Bin\QQScLauncher.exe")),
            None,
        )
        .as_deref(),
        Some("qq")
    );
    assert_eq!(
        resolve_app_family_stem(Some(Path::new(r"C:\Program Files\Tencent\QQNT\QQ.exe")), None)
            .as_deref(),
        Some("qq")
    );
    assert_eq!(
        resolve_app_family_stem(None, Some("Tencent.QQ_1234567890abc!App")).as_deref(),
        Some("qq")
    );
    assert_eq!(
        resolve_app_family_stem(
            Some(Path::new(r"shell:AppsFolder\Tencent.QQ_1234567890abc!App")),
            None,
        )
        .as_deref(),
        Some("qq")
    );
    assert_eq!(
        resolve_app_family_stem(
            Some(Path::new(r"C:\Windows\System32\ApplicationFrameHost.exe")),
            Some("Tencent.QQ_1234567890abc!App"),
        )
        .as_deref(),
        Some("qq")
    );
    assert_eq!(
        resolve_app_family_stem(Some(Path::new(r"C:\Users\me\AppData\Local\Discord\Update.exe")), None),
        None
    );
    assert_eq!(
        resolve_app_family_stem(Some(Path::new(r"C:\Apps\Tool\launcher.exe")), None),
        None
    );
    assert_eq!(resolve_app_family_stem(None, Some("")), None);
}

