//! Comprehensive verification suite for Module 2:
//! - 4-source `SHGetKnownFolderPath` app scanning (CommonPrograms recursive, UserPrograms recursive,
//!   UserDesktop strict Depth=1, PublicDesktop strict Depth=1)
//! - `.lnk`, Desktop `.exe`, `.appref-ms`, and local-protocol `.url` collection + web/uninstaller/doc/script/folder blacklist
//! - Cross-source smart deduplication (Desktop priority for title/custom icon; distinct `--app-id` preserved)
//! - `ICON_CACHE_VERSION == 3` and stale v1/v2 invalidation
//! - 4-tier High-DPI icon extraction pipeline (`.url` `IconFile`/`IconIndex` + `ExpandEnvironmentStringsW` + largest `.ico` 256px PNG frame,
//!   `.lnk` `GetIconLocation` + negative resource ID + Squirrel `Update.exe --processStart` penetration,
//!   native PE `PrivateExtractIconsW(256, 256)`, and `IShellItemImageFactory` `SIIGBF_ICONONLY`)
//! - Rewritten `normalize_icon_to_square` defeating Windows `SHIL_JUMBO` 32px corner-stamp trap
//!   and avoiding double white framing with `apply_squircle_tile`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use shell_win32::icon_cache::{DiskIconCache, ICON_CACHE_VERSION, IconCacheKey};
use shell_win32::icons::{
    DEFAULT_ICON_SIZE, IconRgba, StraightIconRgba, apply_squircle_tile,
    decode_largest_ico_or_image_bytes, expand_env_strings, extract_icon_for_shortcut,
    extract_icon_from_path, normalize_icon_to_square, parse_url_shortcut_fields,
    resolve_squirrel_wrapper_targets,
};
use shell_win32::indexer::{
    AppCategory, AppScanRoot, ScanRootKind, SpotlightIndexer, is_supported_launch_url,
    normalize_shortcut_arguments, scan_app_roots,
};
use shell_win32::tray::encode_rgba_png_wic;
use shell_win32::ComGuard;

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rune-launcher-icons-spec-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Creates a genuine Windows `.lnk` shell link via `IShellLinkW` + `IPersistFile::Save`.
fn create_real_lnk(
    lnk_path: &Path,
    target: &Path,
    args: &str,
    icon_loc: Option<(&Path, i32)>,
) {
    let _com = ComGuard::init_sta();
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .expect("CoCreateInstance(ShellLink)");
    let target_w = HSTRING::from(target.as_os_str());
    unsafe { link.SetPath(&target_w) }.expect("IShellLinkW::SetPath");
    if !args.is_empty() {
        let args_w = HSTRING::from(args);
        unsafe { link.SetArguments(&args_w) }.expect("IShellLinkW::SetArguments");
    }
    if let Some((icon_path, icon_index)) = icon_loc {
        let icon_w = HSTRING::from(icon_path.as_os_str());
        unsafe { link.SetIconLocation(&icon_w, icon_index) }
            .expect("IShellLinkW::SetIconLocation");
    }
    let persist: IPersistFile = link.cast().expect("cast IPersistFile");
    let save_w = HSTRING::from(lnk_path.as_os_str());
    unsafe { persist.Save(&save_w, true) }.expect("IPersistFile::Save");
}

/// Builds a valid multi-frame Windows `.ico` container embedding PNG-compressed frames.
fn build_png_ico(frames: &[(u32, [u8; 4])]) -> Vec<u8> {
    let mut pngs: Vec<(u32, Vec<u8>)> = Vec::with_capacity(frames.len());
    for &(dim, rgba) in frames {
        let mut pixels = Vec::with_capacity((dim * dim * 4) as usize);
        for _ in 0..(dim * dim) {
            pixels.extend_from_slice(&rgba);
        }
        let encoded = encode_rgba_png_wic(dim, dim, &pixels).expect("encode PNG frame for ICO");
        pngs.push((dim, encoded));
    }

    let count = pngs.len() as u16;
    let header_size = 6 + (pngs.len() * 16);
    let mut ico = Vec::with_capacity(header_size + 4096);
    ico.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // idType = ICO
    ico.extend_from_slice(&count.to_le_bytes());

    let mut offset = header_size as u32;
    for (dim, payload) in &pngs {
        let b_dim = if *dim >= 256 { 0u8 } else { *dim as u8 };
        ico.push(b_dim); // bWidth
        ico.push(b_dim); // bHeight
        ico.push(0); // bColorCount
        ico.push(0); // bReserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
        ico.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        ico.extend_from_slice(&(payload.len() as u32).to_le_bytes()); // dwBytesInRes
        ico.extend_from_slice(&offset.to_le_bytes()); // dwImageOffset
        offset += payload.len() as u32;
    }
    for (_, payload) in pngs {
        ico.extend_from_slice(&payload);
    }
    ico
}

fn pixel_at(icon: &IconRgba, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y as usize) * (icon.width as usize) + (x as usize)) * 4;
    [
        icon.pixels[idx],
        icon.pixels[idx + 1],
        icon.pixels[idx + 2],
        icon.pixels[idx + 3],
    ]
}

// ---------------------------------------------------------------------------
// 1. 4-Source KnownFolder Discovery & Desktop Depth = 1 Containment
// ---------------------------------------------------------------------------

#[test]
fn indexer_default_scan_roots_use_known_folders_with_desktop_depth_1() {
    let roots = SpotlightIndexer::default_scan_roots();
    assert!(
        roots.len() >= 3,
        "expected CommonPrograms, UserPrograms, UserDesktop (and PublicDesktop) from SHGetKnownFolderPath, got {roots:?}"
    );
    let common = roots
        .iter()
        .find(|r| r.kind == ScanRootKind::CommonPrograms)
        .expect("CommonPrograms root present");
    assert!(common.recursive && !common.is_desktop);
    assert_eq!(common.path, SpotlightIndexer::programdata_programs_root());

    let user_prog = roots
        .iter()
        .find(|r| r.kind == ScanRootKind::UserPrograms)
        .expect("UserPrograms root present");
    assert!(user_prog.recursive && !user_prog.is_desktop);

    let user_desk = roots
        .iter()
        .find(|r| r.kind == ScanRootKind::UserDesktop)
        .expect("UserDesktop root present");
    assert!(
        !user_desk.recursive && user_desk.is_desktop,
        "UserDesktop must enforce strict Depth = 1 (non-recursive)"
    );

    if let Some(pub_desk) = roots.iter().find(|r| r.kind == ScanRootKind::PublicDesktop) {
        assert!(
            !pub_desk.recursive && pub_desk.is_desktop,
            "PublicDesktop must enforce strict Depth = 1 (non-recursive)"
        );
    }
}

#[test]
fn indexer_desktop_depth_1_never_recurses_into_subfolders_while_programs_do() {
    let tmp = TempDirGuard::new("depth1");
    let common_prog = tmp.path().join("CommonPrograms");
    let user_prog = tmp.path().join("UserPrograms");
    let user_desk = tmp.path().join("UserDesktop");
    let pub_desk = tmp.path().join("PublicDesktop");
    let bins = tmp.path().join("AppsBin");

    fs::create_dir_all(common_prog.join("Vendor").join("Nested")).unwrap();
    fs::create_dir_all(user_prog.join("WeChat")).unwrap();
    fs::create_dir_all(user_desk.join("MyCodeRepo").join("target").join("debug")).unwrap();
    fs::create_dir_all(pub_desk.join("PublicSubdir")).unwrap();
    fs::create_dir_all(&bins).unwrap();

    // Real dummy executable targets.
    let bin_common = bins.join("CommonApp.exe");
    let bin_wechat = bins.join("WeChat.exe");
    let bin_desk_lnk = bins.join("DeskLinked.exe");
    let bin_nested_lnk = bins.join("ShouldNeverAppear.exe");
    for p in [&bin_common, &bin_wechat, &bin_desk_lnk, &bin_nested_lnk] {
        fs::write(p, b"MZ").unwrap();
    }

    // Start Menu Programs (recursive): nested `.lnk` MUST be discovered.
    create_real_lnk(
        &common_prog.join("Vendor").join("Nested").join("CommonApp.lnk"),
        &bin_common,
        "",
        None,
    );
    create_real_lnk(
        &user_prog.join("WeChat").join("微信.lnk"),
        &bin_wechat,
        "",
        None,
    );

    // UserDesktop Depth=1: top-level green `.exe`, `.lnk`, `.appref-ms` MUST be discovered.
    fs::write(user_desk.join("GreenTool.exe"), b"MZ").unwrap();
    create_real_lnk(&user_desk.join("DeskLinked.lnk"), &bin_desk_lnk, "", None);
    fs::write(user_desk.join("ClickOnceApp.appref-ms"), b"clickonce").unwrap();

    // UserDesktop Depth >= 2: code repo test binaries and nested `.lnk` MUST NEVER be scanned!
    fs::write(
        user_desk
            .join("MyCodeRepo")
            .join("target")
            .join("debug")
            .join("repo_test_binary.exe"),
        b"MZ",
    )
    .unwrap();
    create_real_lnk(
        &user_desk.join("MyCodeRepo").join("NestedShortcut.lnk"),
        &bin_nested_lnk,
        "",
        None,
    );

    // PublicDesktop Depth=1 vs Depth >= 2.
    fs::write(pub_desk.join("PublicGreen.exe"), b"MZ").unwrap();
    fs::write(
        pub_desk.join("PublicSubdir").join("PublicNested.exe"),
        b"MZ",
    )
    .unwrap();

    let entries = scan_app_roots(&[
        AppScanRoot::common_programs(common_prog),
        AppScanRoot::user_programs(user_prog),
        AppScanRoot::user_desktop(user_desk),
        AppScanRoot::public_desktop(pub_desk),
    ]);
    let titles: Vec<&str> = entries.iter().map(|e| e.title.as_str()).collect();

    for expected in [
        "CommonApp",
        "微信",
        "GreenTool",
        "DeskLinked",
        "ClickOnceApp",
        "PublicGreen",
    ] {
        assert!(
            titles.contains(&expected),
            "expected '{expected}' in scanned entries, got {titles:?}"
        );
    }
    for forbidden in ["repo_test_binary", "NestedShortcut", "PublicNested"] {
        assert!(
            !titles.contains(&forbidden),
            "Desktop Depth=1 violation: nested '{forbidden}' leaked into entries {titles:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 2. Cross-Source Smart Deduplication & Distinct `--app-id` Preservation
// ---------------------------------------------------------------------------

#[test]
fn indexer_cross_source_dedup_prefers_desktop_and_keeps_distinct_app_ids() {
    let tmp = TempDirGuard::new("dedup");
    let common_prog = tmp.path().join("CommonPrograms");
    let user_prog = tmp.path().join("UserPrograms");
    let user_desk = tmp.path().join("UserDesktop");
    let bins = tmp.path().join("Bin");
    fs::create_dir_all(&common_prog).unwrap();
    fs::create_dir_all(&user_prog).unwrap();
    fs::create_dir_all(&user_desk).unwrap();
    fs::create_dir_all(&bins).unwrap();

    let code_exe = bins.join("Code.exe");
    let chrome_proxy = bins.join("chrome_proxy.exe");
    let custom_ico = bins.join("custom_desktop.ico");
    fs::write(&code_exe, b"MZ").unwrap();
    fs::write(&chrome_proxy, b"MZ").unwrap();
    fs::write(&custom_ico, build_png_ico(&[(256, [10, 180, 90, 255])])).unwrap();

    // Same target `Code.exe` in Start Menu and Desktop (Desktop renamed + custom icon).
    let sm_code_lnk = user_prog.join("Visual Studio Code.lnk");
    let desk_code_lnk = user_desk.join("My VSCode.lnk");
    create_real_lnk(&sm_code_lnk, &code_exe, "", None);
    create_real_lnk(&desk_code_lnk, &code_exe, "", Some((&custom_ico, 0)));

    // Same host `chrome_proxy.exe` with TWO different `--app-id` values -> MUST stay 2 apps!
    create_real_lnk(
        &user_prog.join("YouTube PWA.lnk"),
        &chrome_proxy,
        "--profile-directory=Default --app-id=aaaa1111bbbb",
        None,
    );
    create_real_lnk(
        &user_prog.join("Linear PWA.lnk"),
        &chrome_proxy,
        "--profile-directory=Default --app-id=cccc2222dddd",
        None,
    );
    // Duplicate of YouTube PWA on Desktop (with whitespace/casing difference in args) -> merges to 1!
    create_real_lnk(
        &user_desk.join("YouTube Desk.lnk"),
        &chrome_proxy,
        "  --PROFILE-DIRECTORY=Default   --app-id=AAAA1111BBBB ",
        None,
    );

    // Desktop green `.exe` + Start Menu `.lnk` pointing to the same `.exe` -> merges to 1!
    let green_exe = user_desk.join("Everything.exe");
    fs::write(&green_exe, b"MZ").unwrap();
    create_real_lnk(&common_prog.join("Everything.lnk"), &green_exe, "", None);

    // Duplicate Steam `.url` across Desktop and Start Menu -> merges to 1 with Desktop title!
    fs::write(
        common_prog.join("CS2 StartMenu.url"),
        "[InternetShortcut]\nURL=STEAM://RUNGAMEID/730/\n",
    )
    .unwrap();
    fs::write(
        user_desk.join("Counter-Strike 2.url"),
        "[InternetShortcut]\nURL=steam://rungameid/730\n",
    )
    .unwrap();

    let entries = scan_app_roots(&[
        AppScanRoot::common_programs(common_prog),
        AppScanRoot::user_programs(user_prog),
        AppScanRoot::user_desktop(user_desk),
    ]);

    // 1. Code.exe deduplicated to 1 entry with Desktop title & Desktop shortcut path.
    let code_entries: Vec<_> = entries
        .iter()
        .filter(|e| e.title.contains("Code") || e.title.contains("VSCode"))
        .collect();
    assert_eq!(
        code_entries.len(),
        1,
        "Desktop + Start Menu Code.lnk must deduplicate into 1 entry, got {code_entries:?}"
    );
    assert_eq!(code_entries[0].title, "My VSCode");
    assert_eq!(code_entries[0].launch_path.as_deref(), Some(desk_code_lnk.as_path()));
    assert_eq!(code_entries[0].icon_path.as_deref(), Some(desk_code_lnk.as_path()));

    // 2. Two distinct chrome_proxy `--app-id` PWAs preserved; Desktop duplicate of YouTube merged!
    let pwa_titles: Vec<&str> = entries
        .iter()
        .filter(|e| e.title.contains("YouTube") || e.title.contains("Linear"))
        .map(|e| e.title.as_str())
        .collect();
    assert_eq!(
        pwa_titles.len(),
        2,
        "distinct --app-id shortcuts must stay 2 independent apps while merging Desktop dup: {pwa_titles:?}"
    );
    assert!(pwa_titles.contains(&"YouTube Desk"));
    assert!(pwa_titles.contains(&"Linear PWA"));

    // 3. Green `.exe` + Start Menu `.lnk` targeting it deduplicated to 1 entry.
    let ev_count = entries
        .iter()
        .filter(|e| e.title == "Everything")
        .count();
    assert_eq!(ev_count, 1);

    // 4. Steam `.url` deduplicated to 1 entry preferring Desktop title.
    let cs_entries: Vec<_> = entries
        .iter()
        .filter(|e| e.title.contains("CS2") || e.title.contains("Counter-Strike"))
        .collect();
    assert_eq!(cs_entries.len(), 1);
    assert_eq!(cs_entries[0].title, "Counter-Strike 2");
    assert_eq!(cs_entries[0].category, AppCategory::Games);

    // Pure argument normalizer sanity check.
    assert_eq!(
        normalize_shortcut_arguments("  --Profile-Directory=Default   --app-id=XYZ "),
        "--profile-directory=default --app-id=xyz"
    );
}

// ---------------------------------------------------------------------------
// 3. `.url` Protocol Whitelist & Uninstaller / Document / Folder / Script Blacklist
// ---------------------------------------------------------------------------

#[test]
fn indexer_filters_web_urls_uninstallers_docs_folders_and_cli_scripts() {
    assert!(is_supported_launch_url("steam://rungameid/730"));
    assert!(is_supported_launch_url("STEAM://launch/570/dialog"));
    assert!(is_supported_launch_url(
        "com.epicgames.launcher://apps/Sugar?action=launch&silent=true"
    ));
    assert!(is_supported_launch_url("goggalaxy://openGameView/12345"));
    assert!(!is_supported_launch_url("https://cmake.org/documentation/"));
    assert!(!is_supported_launch_url("http://example.com"));
    assert!(!is_supported_launch_url("file:///C:/Users/demo/readme.html"));
    assert!(!is_supported_launch_url("mailto:support@example.com"));
    assert!(!is_supported_launch_url("steam://url/StoreAppPage/730"));

    let tmp = TempDirGuard::new("blacklist");
    let prog = tmp.path().join("CommonPrograms");
    let desk = tmp.path().join("UserDesktop");
    let bins = tmp.path().join("Bin");
    let folder_target = tmp.path().join("SomeNormalFolder");
    fs::create_dir_all(&prog).unwrap();
    fs::create_dir_all(&desk).unwrap();
    fs::create_dir_all(&bins).unwrap();
    fs::create_dir_all(&folder_target).unwrap();

    // Valid apps.
    let real_exe = bins.join("RealApp.exe");
    fs::write(&real_exe, b"MZ").unwrap();
    create_real_lnk(&prog.join("RealApp.lnk"), &real_exe, "", None);
    fs::write(
        desk.join("Dota 2.url"),
        "[InternetShortcut]\nURL=steam://rungameid/570\n",
    )
    .unwrap();
    fs::write(
        desk.join("Alan Wake 2.url"),
        "[InternetShortcut]\nURL=com.epicgames.launcher://apps/aw2?action=launch\n",
    )
    .unwrap();

    // Filtered `.url` web docs.
    fs::write(
        prog.join("CMake Documentation.url"),
        "[InternetShortcut]\nURL=https://cmake.org/cmake/help/latest/\n",
    )
    .unwrap();
    fs::write(
        desk.join("Project Website.url"),
        "[InternetShortcut]\nURL=http://example.org\n",
    )
    .unwrap();

    // Uninstallers.
    let unins_exe = bins.join("unins000.exe");
    let uninst_exe = bins.join("uninst.exe");
    fs::write(&unins_exe, b"MZ").unwrap();
    fs::write(&uninst_exe, b"MZ").unwrap();
    create_real_lnk(&prog.join("Uninstall RealApp.lnk"), &real_exe, "", None);
    create_real_lnk(&prog.join("Remove Tool.lnk"), &unins_exe, "", None);
    create_real_lnk(&prog.join("App Cleaner.lnk"), &uninst_exe, "", None);
    create_real_lnk(&prog.join("卸载测试软件.lnk"), &real_exe, "", None);
    fs::write(desk.join("unins001.exe"), b"MZ").unwrap();

    // Documents & help files.
    for doc_name in ["guide.chm", "help.hlp", "manual.pdf", "README.md", "notes.txt", "index.html"]
    {
        let doc = bins.join(doc_name);
        fs::write(&doc, b"doc").unwrap();
        let lnk_name = format!("Open_{doc_name}.lnk");
        create_real_lnk(&prog.join(lnk_name), &doc, "", None);
    }
    create_real_lnk(&prog.join("App README.lnk"), &real_exe, "", None);
    create_real_lnk(&prog.join("MIT License.lnk"), &real_exe, "", None);

    // Folder shortcut.
    create_real_lnk(&desk.join("My Projects Folder.lnk"), &folder_target, "", None);

    // CLI scripts.
    let bat_file = bins.join("diag.bat");
    let ps1_file = bins.join("diag.ps1");
    let cmd_file = bins.join("helper.cmd");
    for s in [&bat_file, &ps1_file, &cmd_file] {
        fs::write(s, b"echo hi").unwrap();
    }
    create_real_lnk(&prog.join("Run Diag Bat.lnk"), &bat_file, "", None);
    create_real_lnk(&prog.join("Run Diag PS1.lnk"), &ps1_file, "", None);
    create_real_lnk(&prog.join("Run Helper Cmd.lnk"), &cmd_file, "", None);
    let system_cmd = Path::new(r"C:\Windows\System32\cmd.exe");
    if system_cmd.exists() {
        create_real_lnk(
            &prog.join("Diag via Cmd.lnk"),
            system_cmd,
            r"/c C:\Temp\diag.bat",
            None,
        );
    }

    let entries = scan_app_roots(&[
        AppScanRoot::common_programs(prog),
        AppScanRoot::user_desktop(desk),
    ]);
    let mut titles: Vec<String> = entries.into_iter().map(|e| e.title).collect();
    titles.sort();

    assert_eq!(
        titles,
        vec![
            "Alan Wake 2".to_string(),
            "Dota 2".to_string(),
            "RealApp".to_string(),
        ],
        "blacklist & protocol filter must keep only real launchable apps and game protocol URLs"
    );
}

// ---------------------------------------------------------------------------
// 4. Squirrel `Update.exe --processStart` Penetration & 4-Tier Icon Pipeline
// ---------------------------------------------------------------------------

#[test]
fn icon_squirrel_update_exe_penetration_picks_newest_version_and_app_ico() {
    let tmp = TempDirGuard::new("squirrel");
    let root = tmp.path().join("FooApp");
    let update_exe = root.join("Update.exe");
    let v_old = root.join("app-1.2.9");
    let v_mid = root.join("app-1.3.0");
    let v_new = root.join("app-1.10.2");
    fs::create_dir_all(&v_old).unwrap();
    fs::create_dir_all(&v_mid).unwrap();
    fs::create_dir_all(&v_new).unwrap();

    fs::write(&update_exe, b"stub").unwrap();
    fs::write(v_old.join("Foo.exe"), b"stub").unwrap();
    fs::write(v_mid.join("Foo.exe"), b"stub").unwrap();
    fs::write(v_new.join("Foo.exe"), b"stub").unwrap();
    let app_ico = root.join("app.ico");
    // Real 256x256 emerald-green PNG inside `.ico`!
    fs::write(&app_ico, build_png_ico(&[(256, [24, 210, 96, 255])])).unwrap();

    let targets = resolve_squirrel_wrapper_targets(&update_exe, "--processStart Foo.exe");
    assert_eq!(
        targets,
        vec![
            v_new.join("Foo.exe"),
            v_mid.join("Foo.exe"),
            v_old.join("Foo.exe"),
            app_ico.clone(),
        ],
        "must order app-* versions semantically newest-first (1.10.2 > 1.3.0 > 1.2.9) then app.ico"
    );

    // End-to-end Tier 2 `.lnk` pointing to `Update.exe --processStart Foo.exe` with no PE icons
    // in stub exes -> penetrates all the way to `app.ico` and extracts the 256x256 emerald icon!
    let lnk = tmp.path().join("FooApp.lnk");
    create_real_lnk(&lnk, &update_exe, "--processStart Foo.exe", None);

    let extracted = extract_icon_from_path(&lnk, DEFAULT_ICON_SIZE)
        .expect("Squirrel .lnk must penetrate Update.exe and decode sibling app.ico");
    assert_eq!((extracted.width, extracted.height), (256, 256));
    let center = pixel_at(&extracted, 128, 128);
    assert_eq!(center[3], 255);
    assert!(
        center[1] > 180 && center[0] < 60,
        "expected emerald-green center from sibling app.ico, got {center:?}"
    );
}

#[test]
fn icon_url_tier1_expands_env_and_picks_256px_png_ico_frame_over_16px_frame0() {
    let tmp = TempDirGuard::new("url-tier1");
    let multi_ico = tmp.path().join("multi.ico");
    // Frame 0 = tiny 16x16 RED; Frame 1 = crisp 256x256 BLUE PNG!
    let ico_bytes = build_png_ico(&[(16, [230, 30, 30, 255]), (256, [20, 110, 245, 255])]);
    fs::write(&multi_ico, &ico_bytes).unwrap();

    // Direct decoder check: must choose 256x256 BLUE frame, never 16x16 RED frame 0.
    let decoded = decode_largest_ico_or_image_bytes(&ico_bytes).expect("decode multi-frame ICO");
    assert_eq!((decoded.width, decoded.height), (256, 256));
    let raw_center = pixel_at(&decoded, 128, 128);
    assert!(
        raw_center[2] > 220 && raw_center[0] < 50,
        "must pick 256x256 blue frame over 16x16 red frame 0, got {raw_center:?}"
    );

    // Tier 1 `.url` extraction.
    let url_file = tmp.path().join("BlueGame.url");
    fs::write(
        &url_file,
        format!(
            "[InternetShortcut]\nURL=steam://rungameid/570\nIconFile={}\nIconIndex=0\n",
            multi_ico.display()
        ),
    )
    .unwrap();
    let parsed = parse_url_shortcut_fields(&url_file);
    assert_eq!(parsed.url.as_deref(), Some("steam://rungameid/570"));
    assert_eq!(parsed.icon_index, 0);

    let extracted = extract_icon_for_shortcut(Some(&url_file), Some(&url_file), 256)
        .expect(".url Tier 1 extraction must succeed");
    assert_eq!((extracted.width, extracted.height), (256, 256));
    let center = pixel_at(&extracted, 128, 128);
    assert_eq!(center[3], 255);
    assert!(
        center[2] > 220 && center[0] < 50,
        ".url Tier 1 must extract the 256x256 blue PNG frame, got {center:?}"
    );

    // ExpandEnvironmentStringsW verification + negative resource ID in `.lnk`.
    let expanded = expand_env_strings(r"%SystemRoot%\System32\notepad.exe");
    assert!(
        !expanded.contains('%') && expanded.to_ascii_lowercase().ends_with(r"\system32\notepad.exe"),
        "ExpandEnvironmentStringsW failed: {expanded}"
    );
    let imageres = Path::new(r"C:\Windows\System32\imageres.dll");
    let notepad = Path::new(r"C:\Windows\System32\notepad.exe");
    if imageres.exists() && notepad.exists() {
        let neg_lnk = tmp.path().join("NegResId.lnk");
        create_real_lnk(
            &neg_lnk,
            notepad,
            "",
            Some((Path::new(r"%SystemRoot%\System32\imageres.dll"), -55)),
        );
        let neg_icon = extract_icon_from_path(&neg_lnk, 256)
            .expect(".lnk with %SystemRoot% and negative resource ID -55 must extract");
        assert_eq!((neg_icon.width, neg_icon.height), (256, 256));
        assert!(neg_icon.pixels.as_chunks::<4>().0.iter().any(|px| px[3] > 200));
    }
}

// ---------------------------------------------------------------------------
// 5. ICON_CACHE_VERSION == 5 Verification
// ---------------------------------------------------------------------------

#[test]
fn icon_cache_version_is_bumped_and_invalidates_older_files() {
    assert_eq!(ICON_CACHE_VERSION, 5);
    let tmp = TempDirGuard::new("cache-v3");
    let cache = DiskIconCache::new(tmp.path().to_path_buf());
    let key = IconCacheKey::from_file_parts(r"C:\Apps\Demo.exe", 42, 1024, 256, true);
    let icon = StraightIconRgba {
        width: 16,
        height: 16,
        pixels: vec![0xEE; 16 * 16 * 4],
    };
    cache.write_straight(key, &icon).expect("write v3 cache");
    assert_eq!(cache.read_straight(key), Some(icon));

    // Downgrade version header to v2 or v1 -> must invalidate automatically.
    let path = cache.entry_path(key);
    let mut bytes = fs::read(&path).unwrap();
    bytes[8..12].copy_from_slice(&3u32.to_le_bytes());
    fs::write(&path, &bytes).unwrap();
    assert!(cache.read_straight(key).is_none());
    bytes[8..12].copy_from_slice(&2u32.to_le_bytes());
    fs::write(&path, &bytes).unwrap();
    assert!(cache.read_straight(key).is_none());
    bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
    fs::write(&path, &bytes).unwrap();
    assert!(cache.read_straight(key).is_none());
}

// ---------------------------------------------------------------------------
// 6. Mandatory Core Test: Defeating SHIL_JUMBO 32px Top-Left Stamp Trap
// ---------------------------------------------------------------------------

#[test]
fn icon_normalize_defeats_shil_jumbo_32px_top_left_stamp_and_avoids_double_white_box() {
    // Construct a 256x256 bitmap with opaque crimson pixels strictly in top-left 32x32 (0..32, 0..32)
    // and completely transparent everywhere else — reproducing Windows SHIL_JUMBO 32px stamp bug!
    let mut canvas = vec![0u8; 256 * 256 * 4];
    for y in 0..32usize {
        for x in 0..32usize {
            let idx = (y * 256 + x) * 4;
            canvas[idx..idx + 4].copy_from_slice(&[220, 48, 36, 255]);
        }
    }

    let normalized = normalize_icon_to_square(256, 256, canvas);
    assert_eq!((normalized.width, normalized.height), (256, 256));

    // Strict premultiplied alpha invariant everywhere (r, g, b <= a).
    for &[r, g, b, a] in normalized.pixels.as_chunks::<4>().0 {
        assert!(r <= a && g <= a && b <= a);
    }

    // Old top-left corner must be completely empty transparent margin now (zero residual stamp).
    assert_eq!(pixel_at(&normalized, 0, 0)[3], 0);
    assert_eq!(pixel_at(&normalized, 8, 8)[3], 0);
    assert_eq!(pixel_at(&normalized, 14, 14)[3], 0);

    // Measure the upscaled centered crimson glyph bounding box (distinct from neutral silver-mist plate).
    let mut g_min_x = 256u32;
    let mut g_max_x = 0u32;
    let mut g_min_y = 256u32;
    let mut g_max_y = 0u32;
    for y in 0..256u32 {
        for x in 0..256u32 {
            let [r, g, b, a] = pixel_at(&normalized, x, y);
            if a > 200 && r > 180 && g < 100 && b < 90 {
                g_min_x = g_min_x.min(x);
                g_max_x = g_max_x.max(x);
                g_min_y = g_min_y.min(y);
                g_max_y = g_max_y.max(y);
            }
        }
    }
    let glyph_w = g_max_x.saturating_sub(g_min_x) + 1;
    let glyph_h = g_max_y.saturating_sub(g_min_y) + 1;
    assert!(
        glyph_w >= 140 && glyph_h >= 140,
        "SHIL_JUMBO 32x32 top-left stamp MUST be cropped and upscaled to >= 140px (target ~148px), got {glyph_w}x{glyph_h}"
    );
    assert!(
        glyph_w <= 156 && glyph_h <= 156,
        "Branch B glyph must remain ~64%~68% (~148px) of 224px plate, got {glyph_w}x{glyph_h}"
    );

    // Verify centered placement (within +-2px of 128, 128).
    let g_cx = (g_min_x + g_max_x) as f32 * 0.5;
    let g_cy = (g_min_y + g_max_y) as f32 * 0.5;
    assert!((g_cx - 127.5).abs() <= 2.0 && (g_cy - 127.5).abs() <= 2.0);

    // At `(12,12)` outside the +3px bleed around `[16..240]`, alpha stays 0; `(14,14)` is also outside the superellipse bleed.
    // Wait: let's verify plate_top/plate_bot and glyph size below.
    let plate_top = pixel_at(&normalized, 128, 28);
    let plate_bot = pixel_at(&normalized, 128, 228);
    assert_eq!(plate_top[3], 255);
    assert_eq!(plate_bot[3], 255);
    assert!(
        plate_top[0] >= 240 && plate_top[2] >= 244 && plate_bot[0] <= 236 && plate_top[0] > plate_bot[0] + 8,
        "Branch B plate must grade #F6F7FA -> #E5E8F0, got top={plate_top:?} bot={plate_bot:?}"
    );

    // Verify `apply_squircle_tile(&normalized, 128)` does NOT double-box or re-shrink Branch B!
    let tiled_128 = apply_squircle_tile(&normalized, 128);
    assert_eq!((tiled_128.width, tiled_128.height), (128, 128));
    let mut t_min_x = 128u32;
    let mut t_max_x = 0u32;
    for y in 0..128u32 {
        for x in 0..128u32 {
            let [r, g, b, a] = pixel_at(&tiled_128, x, y);
            if a > 200 && r > 170 && g < 110 && b < 100 {
                t_min_x = t_min_x.min(x);
                t_max_x = t_max_x.max(x);
            }
        }
    }
    let tiled_glyph_w = t_max_x.saturating_sub(t_min_x) + 1;
    assert!(
        tiled_glyph_w >= 70,
        "apply_squircle_tile must NOT double-box/re-shrink Branch B glyph (expected ~74px at 128px, got {tiled_glyph_w}px)"
    );
}

#[test]
fn icon_normalize_handles_branch_a_modern_and_medium_65_to_95_without_white_border() {
    // Branch A: Modern 256x256 full-bleed blue square -> clipped to 224x224 squircle, no white border.
    let mut full_blue = vec![0u8; 256 * 256 * 4];
    for px in full_blue.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[20, 120, 240, 255]);
    }
    let norm_a = normalize_icon_to_square(256, 256, full_blue);
    assert_eq!((norm_a.width, norm_a.height), (256, 256));
    assert_eq!(pixel_at(&norm_a, 4, 4)[3], 0, "outer 16px margin transparent");
    let edge_inside = pixel_at(&norm_a, 128, 22);
    assert_eq!(edge_inside[3], 255);
    assert!(
        edge_inside[2] > 220 && edge_inside[0] < 40,
        "Branch A modern icon must stay pure blue right up to the squircle edge (no redundant white border): {edge_inside:?}"
    );

    // Medium (76x76 centered in 256x256): must crop transparent padding and upscale to 224x224.
    let mut medium = vec![0u8; 256 * 256 * 4];
    for y in 90..166usize {
        for x in 90..166usize {
            let idx = (y * 256 + x) * 4;
            medium[idx..idx + 4].copy_from_slice(&[40, 190, 90, 255]);
        }
    }
    let norm_mid = normalize_icon_to_square(256, 256, medium);
    let mut m_min_x = 256u32;
    let mut m_max_x = 0u32;
    for x in 0..256u32 {
        let [_, g, _, a] = pixel_at(&norm_mid, x, 128);
        if a > 200 && g > 150 {
            m_min_x = m_min_x.min(x);
            m_max_x = m_max_x.max(x);
        }
    }
    let mid_w = m_max_x.saturating_sub(m_min_x) + 1;
    assert!(
        mid_w >= 216,
        "medium 76x76 icon must crop whitespace and fill ~224px squircle (never shrink), got {mid_w}px"
    );
}
