use super::*;
use std::time::{Duration, Instant};

use crate::icons::DOCK_ICON_SIZE;

fn unique_test_dir(tag: &str) -> PathBuf {
    let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "rune-icon-cache-{tag}-{}-{seq}",
        std::process::id()
    ))
}

#[test]
fn disk_icon_cache_roundtrip_hit_miss_and_corrupt_rejection() {
    let dir = unique_test_dir("roundtrip");
    let _ = fs::remove_dir_all(&dir);
    let cache = DiskIconCache::new(dir.clone());

    let key = IconCacheKey::from_file_parts(r"c:\apps\demo.exe", 123_456_789, 4096, 64, true);
    assert!(cache.read_straight(key).is_none(), "cold cache must miss");

    let icon = StraightIconRgba {
        width: 64,
        height: 64,
        pixels: vec![0xAA; 64 * 64 * 4],
    };
    cache
        .write_straight(key, &icon)
        .expect("write_straight should succeed");

    let loaded = cache
        .read_straight(key)
        .expect("warm cache must hit immediately");
    assert_eq!(loaded, icon);

    // Corrupt magic header must fail cleanly as cache miss (no panic).
    let entry_path = cache.entry_path(key);
    let mut raw = fs::read(&entry_path).expect("read cached bytes");
    assert_eq!(raw.len(), ICON_CACHE_HEADER_BYTES + 64 * 64 * 4);
    raw[0] = b'X';
    fs::write(&entry_path, &raw).expect("corrupt magic");
    assert!(cache.read_straight(key).is_none());

    // Truncated file must fail cleanly as cache miss.
    raw[0] = ICON_CACHE_MAGIC[0];
    raw.truncate(ICON_CACHE_HEADER_BYTES + 16);
    fs::write(&entry_path, &raw).expect("write truncated");
    assert!(cache.read_straight(key).is_none());

    // Trailing garbage must fail cleanly as cache miss.
    cache.write_straight(key, &icon).unwrap();
    let mut extended = fs::read(&entry_path).unwrap();
    extended.push(0xFF);
    fs::write(&entry_path, &extended).unwrap();
    assert!(cache.read_straight(key).is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn disk_icon_cache_version_5_invalidates_stale_older_files() {
    assert_eq!(ICON_CACHE_VERSION, 5);

    let dir = unique_test_dir("version-mismatch");
    let _ = fs::remove_dir_all(&dir);
    let cache = DiskIconCache::new(dir.clone());

    let key = IconCacheKey::from_file_parts(r"c:\apps\legacy.exe", 999, 1024, 256, true);
    let icon = StraightIconRgba {
        width: 32,
        height: 32,
        pixels: vec![0xCC; 32 * 32 * 4],
    };
    cache
        .write_straight(key, &icon)
        .expect("write v3 icon cache entry");
    assert_eq!(cache.read_straight(key), Some(icon));

    // Rewrite header version field (bytes 8..12) to old v2 and v1 -> must miss so stale small
    // or CPU-clipped stamps are regenerated cleanly with 256px SHIL_JUMBO + bleed.
    let entry_path = cache.entry_path(key);
    let mut raw = fs::read(&entry_path).expect("read cached entry");
    assert_eq!(
        u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]),
        5,
        "header must store ICON_CACHE_VERSION == 5"
    );
    // v3 entries may hold nearest-neighbour blow-ups; v4 entries hold streaked full-bleed corners.
    for old_ver in [4u32, 3u32, 2u32, 1u32] {
        raw[8..12].copy_from_slice(&old_ver.to_le_bytes());
        fs::write(&entry_path, &raw).expect("write old header version");
        assert!(
            cache.read_straight(key).is_none(),
            "stale v{old_ver} icon cache entry must automatically miss under v5"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn disk_icon_cache_invalidates_on_mtime_or_size_change() {
    let dir = unique_test_dir("invalidate");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    // Pure key part sensitivity: mtime, size, icon_tiles, target_px, path normalization.
    let k1 = IconCacheKey::from_file_parts(r"C:\Apps\Demo.exe", 1000, 500, 256, true);
    let k1_case = IconCacheKey::from_file_parts(r"c:\apps\demo.exe", 1000, 500, 256, true);
    let k_mtime = IconCacheKey::from_file_parts(r"C:\Apps\Demo.exe", 1001, 500, 256, true);
    let k_size = IconCacheKey::from_file_parts(r"C:\Apps\Demo.exe", 1000, 501, 256, true);
    let k_tiles = IconCacheKey::from_file_parts(r"C:\Apps\Demo.exe", 1000, 500, 256, false);
    let k_px = IconCacheKey::from_file_parts(r"C:\Apps\Demo.exe", 1000, 500, 128, true);

    assert_eq!(k1, k1_case, "path hash must be ASCII case-insensitive");
    assert_ne!(k1, k_mtime, "mtime change must invalidate cache key");
    assert_ne!(k1, k_size, "file size change must invalidate cache key");
    assert_ne!(k1, k_tiles, "icon_tiles toggle must invalidate cache key");
    assert_ne!(k1, k_px, "target_px change must invalidate cache key");

    // Live file modification test: writing new size invalidates cache lookup automatically.
    let cache = DiskIconCache::new(dir.join("cache"));
    let exe_stub = dir.join("fake_app.exe");
    fs::write(&exe_stub, b"v1-binary").expect("write v1");
    let key_v1 = IconCacheKey::for_path(&exe_stub, 64, true);
    let icon_v1 = StraightIconRgba {
        width: 64,
        height: 64,
        pixels: vec![42u8; 64 * 64 * 4],
    };
    cache.write_straight(key_v1, &icon_v1).unwrap();
    assert_eq!(cache.read_straight(key_v1), Some(icon_v1));

    fs::write(&exe_stub, b"v2-updated-binary-payload").expect("write v2");
    let key_v2 = IconCacheKey::for_path(&exe_stub, 64, true);
    assert_ne!(key_v1, key_v2, "updated file must produce a new cache key");
    assert!(
        cache.read_straight(key_v2).is_none(),
        "stale v1 icon must NOT match updated v2 file"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn disk_icon_cache_warm_read_16_dock_icons_under_15ms() {
    let dir = unique_test_dir("warm-speed");
    let _ = fs::remove_dir_all(&dir);
    let cache = DiskIconCache::new(dir.clone());

    let mut keys = Vec::with_capacity(16);
    let sample = StraightIconRgba {
        width: DOCK_ICON_SIZE,
        height: DOCK_ICON_SIZE,
        pixels: vec![0x77; (DOCK_ICON_SIZE * DOCK_ICON_SIZE * 4) as usize],
    };
    for i in 0..16u32 {
        let k = IconCacheKey::from_file_parts(
            &format!(r"C:\Apps\DockApp{i}\app{i}.exe"),
            1_700_000_000_000_000_000 + u128::from(i),
            100_000 + u64::from(i),
            DOCK_ICON_SIZE,
            true,
        );
        cache.write_straight(k, &sample).expect("seed icon");
        keys.push(k);
    }

    // Prime OS file cache once, then measure warm read of all 16 x 256x256 Dock icons.
    for &k in &keys {
        assert!(cache.read_straight(k).is_some());
    }
    let start = Instant::now();
    let mut total_bytes = 0usize;
    for &k in &keys {
        let icon = cache.read_straight(k).expect("warm icon hit");
        assert_eq!((icon.width, icon.height), (DOCK_ICON_SIZE, DOCK_ICON_SIZE));
        total_bytes += icon.pixels.len();
    }
    let elapsed = start.elapsed();
    assert_eq!(total_bytes, 16 * (DOCK_ICON_SIZE * DOCK_ICON_SIZE * 4) as usize);
    assert!(
        elapsed < Duration::from_millis(15),
        "warm read of 16x256px Dock icons took {:?} (budget < 15ms)",
        elapsed
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn async_dock_icon_loader_returns_placeholder_on_miss_persists_and_hits_warm_cache() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let notepad = PathBuf::from(r"C:\Windows\System32\notepad.exe");
    if !notepad.exists() {
        return;
    }

    let dir = unique_test_dir("async-loader");
    let _ = fs::remove_dir_all(&dir);
    let loader = AsyncDockIconLoader::start_with_cache(DiskIconCache::new(dir.clone()));

    let woke = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let woke_flag = Arc::clone(&woke);
    loader.set_on_ready_wake(Arc::new(move || {
        woke_flag.store(true, Ordering::Release);
    }));

    let entry = DockAppEntry {
        app_id: "test.notepad".into(),
        title: "Notepad".into(),
        exe_path: Some(notepad),
        launch_path: None,
        hwnds: vec![],
        windows: vec![],
        is_pinned: true,
        is_running: false,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 0,
    };

    // Cold call must return immediately with built-in placeholder (no blocking COM on caller).
    let t0 = Instant::now();
    let first = loader.resolve_or_enqueue_app(&entry, DOCK_ICON_SIZE, true, None, 1);
    let cold_lookup_elapsed = t0.elapsed();
    match first {
        DockIconLookup::Pending(ph) => {
            assert_eq!(ph.width, crate::icons::DEFAULT_PLACEHOLDER_ICON_SIZE);
            assert_eq!(ph.height, crate::icons::DEFAULT_PLACEHOLDER_ICON_SIZE);
        }
        DockIconLookup::Hit(_) => panic!("cold empty cache must return Pending placeholder"),
    }
    assert!(
        cold_lookup_elapsed < Duration::from_millis(50),
        "cold lookup must be non-blocking, took {:?}",
        cold_lookup_elapsed
    );

    // Wait for background STA COM worker to extract, persist, and publish over mpsc.
    let mut received = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(item) = loader.drain_ready().into_iter().next() {
            received = Some(item);
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }

    let ready = received.expect("STA worker must deliver extracted icon over mpsc");
    assert!(woke.load(Ordering::Acquire), "wake callback must have fired");
    assert_eq!(
        ready.kind,
        DockIconReadyKind::App {
            app_id: "test.notepad".into(),
            style_hash: 1,
        }
    );
    let extracted = ready.icon.expect("notepad icon extraction must succeed");
    assert_eq!((extracted.width, extracted.height), (DOCK_ICON_SIZE, DOCK_ICON_SIZE));

    // Second lookup must hit the binary disk cache immediately with identical bytes!
    let second = loader.resolve_or_enqueue_app(&entry, DOCK_ICON_SIZE, true, None, 1);
    match second {
        DockIconLookup::Hit(cached) => {
            assert_eq!(cached, extracted);
        }
        DockIconLookup::Pending(_) => panic!("persisted icon must hit warm disk cache"),
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn async_dock_icon_loader_handles_virtual_apps_launcher_and_recycle_bin() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dir = unique_test_dir("async-special");
    let _ = fs::remove_dir_all(&dir);
    let loader = AsyncDockIconLoader::start_with_cache(DiskIconCache::new(dir.clone()));

    let apps_entry = DockAppEntry {
        app_id: APPS_LAUNCHER_APP_ID.into(),
        title: "Apps".into(),
        exe_path: None,
        launch_path: Some(PathBuf::from(APPS_LAUNCHER_APP_ID)),
        hwnds: vec![],
        windows: vec![],
        is_pinned: true,
        is_running: false,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 0,
    };

    assert!(matches!(
        loader.resolve_or_enqueue_app(&apps_entry, DOCK_ICON_SIZE, true, None, 7),
        DockIconLookup::Pending(_)
    ));
    assert!(matches!(
        loader.resolve_or_enqueue_recycle_bin(true, DOCK_ICON_SIZE),
        DockIconLookup::Pending(_)
    ));

    let mut got_apps = false;
    let mut got_trash = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !(got_apps && got_trash) {
        for item in loader.drain_ready() {
            match item.kind {
                DockIconReadyKind::App { ref app_id, .. } if app_id == APPS_LAUNCHER_APP_ID => {
                    let ic = item.icon.expect("apps launcher icon");
                    assert_eq!((ic.width, ic.height), (DOCK_ICON_SIZE, DOCK_ICON_SIZE));
                    got_apps = true;
                }
                DockIconReadyKind::RecycleBin { is_empty: true } => {
                    let ic = item.icon.expect("recycle bin icon");
                    assert!(ic.width >= 32 && ic.height >= 32);
                    got_trash = true;
                }
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(got_apps && got_trash, "both virtual & recycle icons must complete");

    // Warm hits after persistence.
    assert!(matches!(
        loader.resolve_or_enqueue_app(&apps_entry, DOCK_ICON_SIZE, true, None, 7),
        DockIconLookup::Hit(_)
    ));
    assert!(matches!(
        loader.resolve_or_enqueue_recycle_bin(true, DOCK_ICON_SIZE),
        DockIconLookup::Hit(_)
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn async_dock_icon_loader_handles_cjk_launch_paths_without_stalling_subsequent_jobs() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let notepad = PathBuf::from(r"C:\Windows\System32\notepad.exe");
    if !notepad.exists() {
        return;
    }

    let dir = unique_test_dir("async-cjk");
    let _ = fs::remove_dir_all(&dir);
    let loader = AsyncDockIconLoader::start_with_cache(DiskIconCache::new(dir.clone()));

    let apps_entry = DockAppEntry {
        app_id: APPS_LAUNCHER_APP_ID.into(),
        title: "Apps".into(),
        exe_path: None,
        launch_path: Some(PathBuf::from(APPS_LAUNCHER_APP_ID)),
        hwnds: vec![],
        windows: vec![],
        is_pinned: true,
        is_running: false,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 0,
    };
    let cjk_entry = DockAppEntry {
        app_id: "test.cjk.qq".into(),
        title: "QQ".into(),
        exe_path: Some(notepad),
        launch_path: Some(PathBuf::from(
            r"C:\Users\张三丰\AppData\Roaming\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\QQ.lnk",
        )),
        hwnds: vec![],
        windows: vec![],
        is_pinned: true,
        is_running: false,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 0,
    };
    let folder_path = Path::new(r"C:\Windows");

    assert!(matches!(
        loader.resolve_or_enqueue_app(&apps_entry, DOCK_ICON_SIZE, true, None, 1),
        DockIconLookup::Pending(_)
    ));
    assert!(matches!(
        loader.resolve_or_enqueue_app(&cjk_entry, DOCK_ICON_SIZE, true, None, 2),
        DockIconLookup::Pending(_)
    ));
    assert!(matches!(
        loader.resolve_or_enqueue_folder("downloads", folder_path, DOCK_ICON_SIZE),
        DockIconLookup::Pending(_)
    ));
    assert!(matches!(
        loader.resolve_or_enqueue_recycle_bin(true, DOCK_ICON_SIZE),
        DockIconLookup::Pending(_)
    ));

    let mut got_apps = false;
    let mut got_cjk = false;
    let mut got_folder = false;
    let mut got_trash = false;
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline && !(got_apps && got_cjk && got_folder && got_trash) {
        for item in loader.drain_ready() {
            match item.kind {
                DockIconReadyKind::App { ref app_id, .. } if app_id == APPS_LAUNCHER_APP_ID => {
                    assert!(item.icon.is_some());
                    got_apps = true;
                }
                DockIconReadyKind::App { ref app_id, .. } if app_id == "test.cjk.qq" => {
                    let ic = item.icon.expect("CJK path fallback must produce notepad icon");
                    assert_eq!((ic.width, ic.height), (DOCK_ICON_SIZE, DOCK_ICON_SIZE));
                    got_cjk = true;
                }
                DockIconReadyKind::Folder { ref key } if key == "downloads" => {
                    let ic = item.icon.expect("folder icon");
                    assert!(ic.width >= 32 && ic.height >= 32);
                    got_folder = true;
                }
                DockIconReadyKind::RecycleBin { is_empty: true } => {
                    let ic = item.icon.expect("recycle bin icon");
                    assert!(ic.width >= 32 && ic.height >= 32);
                    got_trash = true;
                }
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(5));
    }

    assert!(
        got_apps && got_cjk && got_folder && got_trash,
        "all 4 jobs (apps={got_apps}, cjk={got_cjk}, folder={got_folder}, trash={got_trash}) must finish"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn async_dock_icon_loader_wakes_immediately_when_ready_items_precede_wake_registration() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dir = unique_test_dir("async-early-wake");
    let _ = fs::remove_dir_all(&dir);
    let loader = AsyncDockIconLoader::start_with_cache(DiskIconCache::new(dir.clone()));

    let apps_entry = DockAppEntry {
        app_id: APPS_LAUNCHER_APP_ID.into(),
        title: "Apps".into(),
        exe_path: None,
        launch_path: Some(PathBuf::from(APPS_LAUNCHER_APP_ID)),
        hwnds: vec![],
        windows: vec![],
        is_pinned: true,
        is_running: false,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 0,
    };
    assert!(matches!(
        loader.resolve_or_enqueue_app(&apps_entry, DOCK_ICON_SIZE, true, None, 11),
        DockIconLookup::Pending(_)
    ));

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && loader.ready_count.load(Ordering::Acquire) == 0 {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        loader.ready_count.load(Ordering::Acquire) > 0,
        "worker must push ready item before wake callback registration"
    );

    let woke = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let woke_flag = Arc::clone(&woke);
    loader.set_on_ready_wake(Arc::new(move || {
        woke_flag.store(true, Ordering::Release);
    }));
    assert!(
        woke.load(Ordering::Acquire),
        "set_on_ready_wake must immediately invoke wake callback when ready items are already queued"
    );

    let drained = loader.drain_ready();
    assert_eq!(drained.len(), 1);
    assert_eq!(loader.ready_count.load(Ordering::Acquire), 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn async_dock_icon_loader_panic_isolation_preserves_worker_for_subsequent_jobs() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dir = unique_test_dir("async-panic-isolation");
    let _ = fs::remove_dir_all(&dir);
    let loader = AsyncDockIconLoader::start_with_cache(DiskIconCache::new(dir.clone()));

    loader.enqueue_panic_probe_for_test("panic.probe", 99);
    let apps_entry = DockAppEntry {
        app_id: APPS_LAUNCHER_APP_ID.into(),
        title: "Apps".into(),
        exe_path: None,
        launch_path: Some(PathBuf::from(APPS_LAUNCHER_APP_ID)),
        hwnds: vec![],
        windows: vec![],
        is_pinned: true,
        is_running: false,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 0,
    };
    assert!(matches!(
        loader.resolve_or_enqueue_app(&apps_entry, DOCK_ICON_SIZE, true, None, 100),
        DockIconLookup::Pending(_)
    ));

    let mut saw_panic_none = false;
    let mut saw_apps_icon = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !(saw_panic_none && saw_apps_icon) {
        for item in loader.drain_ready() {
            match item.kind {
                DockIconReadyKind::App { ref app_id, .. } if app_id == "panic.probe" => {
                    assert!(item.icon.is_none(), "panicking job must emit icon: None");
                    saw_panic_none = true;
                }
                DockIconReadyKind::App { ref app_id, .. } if app_id == APPS_LAUNCHER_APP_ID => {
                    assert!(item.icon.is_some(), "worker must survive panic for subsequent jobs");
                    saw_apps_icon = true;
                }
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(5));
    }

    assert!(saw_panic_none && saw_apps_icon);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn launcher_cache_keys_dedup_paths_separate_domains_and_invalidate_on_file_change() {
    let dir = unique_test_dir("launcher-keys");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let shortcut = dir.join("DemoApp.lnk");
    fs::write(&shortcut, b"v1").expect("write shortcut v1");

    let k_both = IconCacheKey::for_launcher_shortcut(
        "app:Demo",
        Some(&shortcut),
        Some(&shortcut),
        128,
    );
    let k_icon_only = IconCacheKey::for_launcher_shortcut(
        "APP:demo",
        Some(&shortcut),
        None,
        128,
    );
    assert_eq!(
        k_both, k_icon_only,
        "identical icon_path and launch_path must deduplicate and compare ASCII case-insensitively"
    );

    let k_uwp = IconCacheKey::for_launcher_uwp("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", 128);
    let k_uwp_lower =
        IconCacheKey::for_launcher_uwp("microsoft.windowsterminal_8wekyb3d8bbwe!app", 128);
    let k_uwp_other_px =
        IconCacheKey::for_launcher_uwp("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", 256);
    assert_eq!(k_uwp, k_uwp_lower);
    assert_ne!(k_uwp, k_uwp_other_px);
    assert_ne!(k_both, k_uwp);

    // Modifying the shortcut file size must invalidate its launcher cache key immediately.
    fs::write(&shortcut, b"v2-updated-shortcut").expect("write shortcut v2");
    let k_after = IconCacheKey::for_launcher_shortcut(
        "app:Demo",
        Some(&shortcut),
        Some(&shortcut),
        128,
    );
    assert_ne!(k_both, k_after, "file change must invalidate launcher shortcut cache key");

    let cache = DiskIconCache::new(dir.join("cache"));
    let payload = StraightIconRgba {
        width: 4,
        height: 4,
        pixels: vec![0x77; 4 * 4 * 4],
    };
    cache.write_straight(k_after, &payload).expect("persist launcher icon");
    assert_eq!(cache.read_straight(k_after), Some(payload));
    assert!(cache.read_straight(k_both).is_none());

    let _ = fs::remove_dir_all(&dir);
}
