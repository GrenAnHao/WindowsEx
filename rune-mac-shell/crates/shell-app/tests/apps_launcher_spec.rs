//! End-to-end Apps Launcher integration tests for Module 2:
//! - 4-source `SpotlightIndexer` catalog feeding `filter_apps_for_launcher` (CommonPrograms,
//!   UserPrograms, UserDesktop Depth=1, PublicDesktop Depth=1)
//! - High-DPI STA icon hydration (`UiIconStore::extract_and_cache_launcher_icon_for_paths`)
//!   across `.url` multi-frame `.ico`, Squirrel `Update.exe` `.lnk`, and legacy 32px `.ico`
//!   (verifying zero double white framing through `normalize_icon_to_square` + `apply_squircle_tile`).

#[allow(dead_code)]
#[path = "../src/apps_launcher.rs"]
mod apps_launcher;
#[allow(dead_code)]
#[path = "../src/genie_actor/mod.rs"]
mod genie_actor;
#[allow(dead_code)]
#[path = "../src/layout/mod.rs"]
mod layout;
#[allow(dead_code)]
#[path = "../src/multi_monitor.rs"]
mod multi_monitor;
#[allow(dead_code)]
#[path = "../src/os_services/mod.rs"]
mod os_services;
#[allow(dead_code)]
#[path = "../src/popovers/mod.rs"]
mod popovers;
#[allow(dead_code)]
#[path = "../src/spotlight.rs"]
mod spotlight;
#[allow(dead_code)]
#[path = "../src/widgets/mod.rs"]
mod widgets;
#[allow(dead_code)]
#[path = "../src/state/mod.rs"]
mod state;
#[allow(dead_code)]
#[path = "../src/watchdog.rs"]
mod watchdog;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rune::{App, AppSpec};
use shell_ui::{
    AppsLauncherCategory, CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP,
    DOCK_WINDOW_HEIGHT_DIP, DockState, MENUBAR_HEIGHT_DIP, MenuBarState, PopoverState,
    SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_WIDTH_DIP, SpotlightState, UiLocale, dock_view,
    menubar_view, popover_view, spotlight_view,
};
use shell_win32::indexer::{AppScanRoot, SpotlightIndexer};
use shell_win32::{ComGuard, PinStore, ShellSettingsStore, encode_rgba_png_wic};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

use apps_launcher::filter_apps_for_launcher;
use layout::compute_shell_layout;
use state::{ShellRuntime, UiIconStore};

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rune-apps-launcher-spec-{tag}-{}-{seq}",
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

fn create_real_lnk(lnk_path: &Path, target: &Path, args: &str) {
    let _com = ComGuard::init_sta();
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .expect("CoCreateInstance(ShellLink)");
    let target_w = HSTRING::from(target.as_os_str());
    unsafe { link.SetPath(&target_w) }.expect("IShellLinkW::SetPath");
    if !args.is_empty() {
        let args_w = HSTRING::from(args);
        unsafe { link.SetArguments(&args_w) }.expect("IShellLinkW::SetArguments");
    }
    let persist: IPersistFile = link.cast().expect("cast IPersistFile");
    let save_w = HSTRING::from(lnk_path.as_os_str());
    unsafe { persist.Save(&save_w, true) }.expect("IPersistFile::Save");
}

fn build_png_ico(frames: &[(u32, [u8; 4])]) -> Vec<u8> {
    let mut pngs: Vec<(u32, Vec<u8>)> = Vec::with_capacity(frames.len());
    for &(dim, rgba) in frames {
        let mut pixels = Vec::with_capacity((dim * dim * 4) as usize);
        for _ in 0..(dim * dim) {
            pixels.extend_from_slice(&rgba);
        }
        let encoded = encode_rgba_png_wic(dim, dim, &pixels).expect("encode PNG");
        pngs.push((dim, encoded));
    }

    let count = pngs.len() as u16;
    let header_size = 6 + (pngs.len() * 16);
    let mut ico = Vec::with_capacity(header_size + 4096);
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&count.to_le_bytes());

    let mut offset = header_size as u32;
    for (dim, payload) in &pngs {
        let b_dim = if *dim >= 256 { 0u8 } else { *dim as u8 };
        ico.push(b_dim);
        ico.push(b_dim);
        ico.push(0);
        ico.push(0);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += payload.len() as u32;
    }
    for (_, payload) in pngs {
        ico.extend_from_slice(&payload);
    }
    ico
}

fn build_test_runtime(dir: &Path, indexer: SpotlightIndexer) -> Arc<ShellRuntime> {
    let pin_store = PinStore::load_or_seed_at(dir.join("pins.json"), Vec::new);
    let settings_store = ShellSettingsStore::load_or_default_at(dir.join("settings.json"));
    let layout = compute_shell_layout((0, 0), (1920, 1080), 1.0);
    let menubar_app = App::new(AppSpec::new(
        "MB",
        (1920.0, MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        menubar_view,
    ));
    let dock_app = App::new(AppSpec::new(
        "Dock",
        (1920.0, DOCK_WINDOW_HEIGHT_DIP),
        DockState::default,
        dock_view,
    ));
    let popover_app = App::new(AppSpec::new(
        "Pop",
        (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP),
        PopoverState::default,
        popover_view,
    ));
    let spotlight_app = App::new(AppSpec::new(
        "Sp",
        (SPOTLIGHT_WIDTH_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP),
        SpotlightState::default,
        spotlight_view,
    ));
    Arc::new(ShellRuntime::new(
        layout,
        true,
        Arc::new(UiIconStore::default()),
        menubar_app.handle(),
        dock_app.handle(),
        popover_app.handle(),
        spotlight_app.handle(),
        Vec::new(),
        pin_store,
        settings_store,
        UiLocale::ZhCn,
        false,
        Some(indexer),
    ))
}

#[test]
fn apps_launcher_four_source_catalog_search_and_high_dpi_icon_hydration() {
    let tmp = TempDirGuard::new("full");
    let common_prog = tmp.path().join("CommonPrograms");
    let user_prog = tmp.path().join("UserPrograms");
    let user_desk = tmp.path().join("UserDesktop");
    let pub_desk = tmp.path().join("PublicDesktop");
    let squirrel_dir = tmp.path().join("SquirrelDemo");
    let bins = tmp.path().join("Bins");
    fs::create_dir_all(user_prog.join("WeChat")).unwrap();
    fs::create_dir_all(&common_prog).unwrap();
    fs::create_dir_all(user_desk.join("NestedCodeRepo")).unwrap();
    fs::create_dir_all(&pub_desk).unwrap();
    fs::create_dir_all(squirrel_dir.join("app-2.0.1")).unwrap();
    fs::create_dir_all(&bins).unwrap();

    // 1. User-level Start Menu app (`微信`) + Squirrel `Update.exe` app.
    let wechat_exe = bins.join("Weixin.exe");
    fs::write(&wechat_exe, b"MZ").unwrap();
    create_real_lnk(&user_prog.join("WeChat").join("微信.lnk"), &wechat_exe, "");

    let update_exe = squirrel_dir.join("Update.exe");
    fs::write(&update_exe, b"stub").unwrap();
    fs::write(squirrel_dir.join("app-2.0.1").join("ChatApp.exe"), b"stub").unwrap();
    fs::write(
        squirrel_dir.join("app.ico"),
        build_png_ico(&[(256, [30, 200, 110, 255])]),
    )
    .unwrap();
    create_real_lnk(
        &common_prog.join("ChatApp.lnk"),
        &update_exe,
        "--processStart ChatApp.exe",
    );

    // 2. Desktop top-level green `.exe` + Steam `.url` with multi-frame `.ico` + legacy 32px `.ico` URL.
    fs::write(user_desk.join("PortableTool.exe"), b"MZ").unwrap();
    fs::write(user_desk.join("NestedCodeRepo").join("ignored_test.exe"), b"MZ").unwrap();

    let blue_multi_ico = bins.join("dota.ico");
    fs::write(
        &blue_multi_ico,
        build_png_ico(&[(16, [240, 20, 20, 255]), (256, [25, 115, 245, 255])]),
    )
    .unwrap();
    fs::write(
        user_desk.join("Dota 2.url"),
        format!(
            "[InternetShortcut]\nURL=steam://rungameid/570\nIconFile={}\nIconIndex=0\n",
            blue_multi_ico.display()
        ),
    )
    .unwrap();

    // Legacy 32x32 crimson `.ico` referenced by a `.url` -> must rescue via Branch B without double-boxing!
    let tiny_32_ico = bins.join("legacy32.ico");
    fs::write(&tiny_32_ico, build_png_ico(&[(32, [220, 48, 36, 255])])).unwrap();
    fs::write(
        pub_desk.join("RetroGame.url"),
        format!(
            "[InternetShortcut]\nURL=com.epicgames.launcher://apps/retro?action=launch\nIconFile={}\nIconIndex=0\n",
            tiny_32_ico.display()
        ),
    )
    .unwrap();

    // Web bookmark & uninstaller noise (must be rejected).
    fs::write(
        common_prog.join("CMake Documentation.url"),
        "[InternetShortcut]\nURL=https://cmake.org/documentation/\n",
    )
    .unwrap();
    create_real_lnk(&common_prog.join("Uninstall WeChat.lnk"), &wechat_exe, "");

    let roots = vec![
        AppScanRoot::common_programs(common_prog),
        AppScanRoot::user_programs(user_prog),
        AppScanRoot::user_desktop(user_desk),
        AppScanRoot::public_desktop(pub_desk),
    ];
    let indexer = SpotlightIndexer::start_with_scan_roots(roots.clone(), roots);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !indexer.is_ready() {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(indexer.is_ready(), "4-source indexer must finish scanning");

    let rt = build_test_runtime(tmp.path(), indexer);

    // Full Apps Launcher catalog includes all 4 sources & excludes noise / Depth>=2 files.
    let all = filter_apps_for_launcher(&rt, &[], "", AppsLauncherCategory::All, true);
    let titles: Vec<&str> = all.iter().map(|e| e.title.as_str()).collect();
    for expected in ["微信", "ChatApp", "PortableTool", "Dota 2", "RetroGame"] {
        assert!(
            titles.contains(&expected),
            "expected '{expected}' in Apps Launcher 4-source catalog, got {titles:?}"
        );
    }
    assert!(!titles.contains(&"ignored_test"));
    assert!(!titles.contains(&"CMake Documentation"));
    assert!(!titles.contains(&"Uninstall WeChat"));

    // Non-empty Pinyin query "wx" overrides Games chip and finds user-level Start Menu `微信`.
    let wx = filter_apps_for_launcher(&rt, &[], "wx", AppsLauncherCategory::Games, true);
    assert_eq!(wx.len(), 1);
    assert_eq!(wx[0].title, "微信");

    // STA High-DPI icon hydration for Steam `.url` (256px blue frame), Squirrel `.lnk` (green app.ico),
    // and legacy 32px `.url` (Branch B rescued without double white framing!).
    let _com = ComGuard::init_sta();

    let dota = all.iter().find(|e| e.title == "Dota 2").unwrap();
    let (dw, dh, drgba) = rt
        .icon_store
        .extract_and_cache_launcher_icon_for_paths(
            &dota.id,
            dota.icon_path.as_deref(),
            dota.launch_path.as_deref(),
        )
        .expect("Dota 2 .url icon hydration");
    assert_eq!((dw, dh), (128, 128));
    let c_idx = (64 * 128 + 64) * 4;
    assert!(
        drgba[c_idx + 2] > 200 && drgba[c_idx] < 60,
        "Dota 2 launcher icon must decode 256px blue PNG frame, got {:?}",
        &drgba[c_idx..c_idx + 4]
    );

    let chat = all.iter().find(|e| e.title == "ChatApp").unwrap();
    let (cw, ch, crgba) = rt
        .icon_store
        .extract_and_cache_launcher_icon_for_paths(
            &chat.id,
            chat.icon_path.as_deref(),
            chat.launch_path.as_deref(),
        )
        .expect("Squirrel ChatApp .lnk icon hydration");
    assert_eq!((cw, ch), (128, 128));
    assert!(
        crgba[c_idx + 1] > 180 && crgba[c_idx] < 60,
        "Squirrel ChatApp launcher icon must penetrate Update.exe to emerald app.ico, got {:?}",
        &crgba[c_idx..c_idx + 4]
    );

    let retro = all.iter().find(|e| e.title == "RetroGame").unwrap();
    let (rw, rh, rrgba) = rt
        .icon_store
        .extract_and_cache_launcher_icon_for_paths(
            &retro.id,
            retro.icon_path.as_deref(),
            retro.launch_path.as_deref(),
        )
        .expect("RetroGame 32px legacy icon hydration");
    assert_eq!((rw, rh), (128, 128));
    // Verify centered crimson glyph inside 128x128 tile stays >= 70px wide (no double white box!).
    let mut min_x = 128u32;
    let mut max_x = 0u32;
    for x in 0..128u32 {
        let idx = (64 * 128 + x as usize) * 4;
        if rrgba[idx + 3] > 200 && rrgba[idx] > 170 && rrgba[idx + 1] < 110 && rrgba[idx + 2] < 100
        {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
        }
    }
    let retro_glyph_w = max_x.saturating_sub(min_x) + 1;
    assert!(
        retro_glyph_w >= 70,
        "legacy 32px launcher icon must upscale cleanly without double-boxing (got {retro_glyph_w}px at 128px)"
    );
}
