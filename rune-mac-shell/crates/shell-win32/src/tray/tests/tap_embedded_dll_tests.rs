use super::*;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Instant;

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_temp_dir(label: &str) -> TempDirGuard {
    let dir = std::env::temp_dir().join(format!(
        "rune_tap_embedded_{label}_{}_{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    TempDirGuard(dir)
}

#[test]
fn materialize_embedded_dll_writes_content_addressed_file_and_cleans_stale() {
    let tmp = make_temp_dir("materialize");
    let cache_dir = tmp.0.join("bin");
    fs::create_dir_all(&cache_dir).unwrap();

    // Seed stale cached DLL/tmp and an unrelated file that must stay untouched.
    let stale_dll = cache_dir.join("tray_tap-0000000000000000.dll");
    let stale_tmp = cache_dir.join("tray_tap-0000000000000000.12.1.tmp");
    let unrelated = cache_dir.join("notes.txt");
    fs::write(&stale_dll, b"old-dll").unwrap();
    fs::write(&stale_tmp, b"old-tmp").unwrap();
    fs::write(&unrelated, b"keep-me").unwrap();

    // Rejects empty embedded payload cleanly.
    let err = materialize_embedded_tray_tap_dll_in(&cache_dir, b"").unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

    let payload = b"MZ\x90\x00embedded-tray-tap-test-payload-v1";
    let first_path = materialize_embedded_tray_tap_dll_in(&cache_dir, payload).unwrap();
    let name = first_path.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("tray_tap-"));
    assert!(name.ends_with(".dll"));
    // "tray_tap-" (9) + 16 hex chars + ".dll" (4) = 29 chars.
    assert_eq!(name.len(), 29);
    assert_eq!(fs::read(&first_path).unwrap(), payload);
    assert!(!stale_dll.exists());
    assert!(!stale_tmp.exists());
    assert!(unrelated.is_file());

    // Idempotent reuse keeps exact same path and contents.
    let second_path = materialize_embedded_tray_tap_dll_in(&cache_dir, payload).unwrap();
    assert_eq!(second_path, first_path);
    assert_eq!(fs::read(&second_path).unwrap(), payload);

    // Corrupted cached file with matching hash name is repaired automatically.
    fs::write(&first_path, b"corrupted").unwrap();
    let repaired = materialize_embedded_tray_tap_dll_in(&cache_dir, payload).unwrap();
    assert_eq!(repaired, first_path);
    assert_eq!(fs::read(&repaired).unwrap(), payload);
}

#[test]
fn resolve_tray_tap_dll_prefers_sibling_and_falls_back_to_embedded_cache() {
    let tmp = make_temp_dir("resolve");
    let bin_dir = tmp.0.join("bin");
    let cache_dir = tmp.0.join("cache");
    fs::create_dir_all(&bin_dir).unwrap();
    let exe_path = bin_dir.join("WindowsEx.exe");
    let sibling_dll = bin_dir.join("tray_tap.dll");
    let embedded = b"MZ\x90\x00fallback-embedded-dll";

    // Neither sibling nor embedded -> None (never creates cache_dir).
    assert_eq!(
        resolve_tray_tap_dll_path_with_embedded(&exe_path, false, None, Some(&cache_dir)),
        None
    );
    assert!(!cache_dir.exists());

    // Sibling present -> uses sibling without creating or writing cache_dir.
    fs::write(&sibling_dll, b"sibling-dll").unwrap();
    let resolved_sibling = resolve_tray_tap_dll_path_with_embedded(
        &exe_path,
        false,
        Some(embedded),
        Some(&cache_dir),
    );
    assert_eq!(resolved_sibling, Some(sibling_dll.clone()));
    assert!(!cache_dir.exists());

    // Sibling absent + embedded present -> extracts into cache_dir.
    fs::remove_file(&sibling_dll).unwrap();
    let resolved_embedded = resolve_tray_tap_dll_path_with_embedded(
        &exe_path,
        false,
        Some(embedded),
        Some(&cache_dir),
    )
    .expect("embedded DLL should materialize");
    assert_eq!(resolved_embedded.parent(), Some(cache_dir.as_path()));
    assert_eq!(fs::read(&resolved_embedded).unwrap(), embedded);
}
