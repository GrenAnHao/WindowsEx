//! Embedded `tray_tap.dll` registration and content-addressed disk materialization.
//!
//! Used exclusively when no sibling `tray_tap.dll` sits next to the running executable. Never
//! falls back to CWD, `%TEMP%`, or `PATH`; extracts to `%LOCALAPPDATA%\rune-mac-shell\bin\`
//! (falling back to `%APPDATA%\rune-mac-shell\bin\` only if `LOCALAPPDATA` is unset).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

use super::client_types::resolve_tray_tap_dll_path_from_exe;

static EMBEDDED_TRAY_TAP_DLL: RwLock<Option<&'static [u8]>> = RwLock::new(None);
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Registers the compile-time embedded `tray_tap.dll` byte slice for on-demand extraction.
pub fn register_embedded_tray_tap_dll(bytes: &'static [u8]) {
    if bytes.is_empty() {
        return;
    }
    if let Ok(mut guard) = EMBEDDED_TRAY_TAP_DLL.write() {
        *guard = Some(bytes);
    }
}

pub(crate) fn registered_embedded_tray_tap_dll() -> Option<&'static [u8]> {
    EMBEDDED_TRAY_TAP_DLL
        .read()
        .ok()
        .and_then(|guard| *guard)
        .filter(|bytes| !bytes.is_empty())
}

/// Resolves the user-private cache directory for the embedded `tray_tap.dll`:
/// `%LOCALAPPDATA%\rune-mac-shell\bin` (or `%APPDATA%\rune-mac-shell\bin` if `LOCALAPPDATA`
/// is unset/empty). Never returns CWD or `%TEMP%`.
pub fn default_embedded_tray_tap_cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var_os("APPDATA").filter(|s| !s.is_empty()))?;
    Some(PathBuf::from(base).join("rune-mac-shell").join("bin"))
}

fn sha256_compress_block(h: &mut [u32; 8], chunk: &[u8; 64]) {
    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
        0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
        0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
        0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
        0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
        0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
        0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
        0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
        0xc671_78f2,
    ];
    let mut w = [0u32; 64];
    for (idx, word) in w[..16].iter_mut().enumerate() {
        let off = idx * 4;
        *word = u32::from_be_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
    }
    for idx in 16..64 {
        let s0 = w[idx - 15].rotate_right(7) ^ w[idx - 15].rotate_right(18) ^ (w[idx - 15] >> 3);
        let s1 = w[idx - 2].rotate_right(17) ^ w[idx - 2].rotate_right(19) ^ (w[idx - 2] >> 10);
        w[idx] = w[idx - 16]
            .wrapping_add(s0)
            .wrapping_add(w[idx - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
    for idx in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = hh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[idx])
            .wrapping_add(w[idx]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        hh = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }
    h[0] = h[0].wrapping_add(a);
    h[1] = h[1].wrapping_add(b);
    h[2] = h[2].wrapping_add(c);
    h[3] = h[3].wrapping_add(d);
    h[4] = h[4].wrapping_add(e);
    h[5] = h[5].wrapping_add(f);
    h[6] = h[6].wrapping_add(g);
    h[7] = h[7].wrapping_add(hh);
}

fn sha256_hex_prefix16(raw: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let (chunks, rem) = raw.as_chunks::<64>();
    for chunk in chunks {
        sha256_compress_block(&mut h, chunk);
    }
    let mut tail = [0u8; 128];
    tail[..rem.len()].copy_from_slice(rem);
    tail[rem.len()] = 0x80;
    let total_blocks = if rem.len() < 56 { 1 } else { 2 };
    let bit_len = (raw.len() as u64).wrapping_mul(8);
    let len_off = total_blocks * 64 - 8;
    tail[len_off..len_off + 8].copy_from_slice(&bit_len.to_be_bytes());
    let (tail_blocks, _) = tail.as_chunks::<64>();
    for block in &tail_blocks[..total_blocks] {
        sha256_compress_block(&mut h, block);
    }
    format!("{:08x}{:08x}", h[0], h[1])
}

fn file_matches_bytes(path: &Path, expected: &[u8]) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if meta.len() != expected.len() as u64 {
        return false;
    }
    fs::read(path).is_ok_and(|actual| actual == expected)
}

fn cleanup_stale_cached_dlls(cache_dir: &Path, keep_name: &str) {
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name == keep_name || !name.starts_with("tray_tap-") {
            continue;
        }
        if name.ends_with(".dll") || name.ends_with(".tmp") {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Materializes `dll_bytes` into `cache_dir/tray_tap-<sha256_16>.dll` if not already up to date.
///
/// Reuses an existing identical DLL without rewriting, stages writes atomically via a PID/seq
/// `.tmp` file in the same directory, handles concurrent rename races or corrupted unlocked files,
/// and opportunistically removes stale `tray_tap-*.{dll,tmp}` files.
pub fn materialize_embedded_tray_tap_dll_in(
    cache_dir: &Path,
    dll_bytes: &[u8],
) -> io::Result<PathBuf> {
    if dll_bytes.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "embedded tray_tap.dll byte slice is empty",
        ));
    }
    fs::create_dir_all(cache_dir)?;

    let tag = sha256_hex_prefix16(dll_bytes);
    let file_name = format!("tray_tap-{tag}.dll");
    let dest = cache_dir.join(&file_name);

    if dest.is_file() && file_matches_bytes(&dest, dll_bytes) {
        cleanup_stale_cached_dlls(cache_dir, &file_name);
        return Ok(dest);
    }

    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = cache_dir.join(format!(
        "tray_tap-{tag}.{}.{seq}.tmp",
        std::process::id()
    ));
    fs::write(&tmp, dll_bytes)?;

    if let Err(first_err) = fs::rename(&tmp, &dest) {
        if file_matches_bytes(&dest, dll_bytes) {
            let _ = fs::remove_file(&tmp);
            cleanup_stale_cached_dlls(cache_dir, &file_name);
            return Ok(dest);
        }
        let _ = fs::remove_file(&dest);
        if let Err(retry_err) = fs::rename(&tmp, &dest) {
            let _ = fs::remove_file(&tmp);
            return Err(if retry_err.kind() == io::ErrorKind::NotFound {
                first_err
            } else {
                retry_err
            });
        }
    }

    cleanup_stale_cached_dlls(cache_dir, &file_name);
    Ok(dest)
}

/// Resolves `tray_tap.dll` with strict sibling priority, falling back to materializing
/// `embedded_bytes` into `cache_dir` only when no sibling DLL is present.
pub fn resolve_tray_tap_dll_path_with_embedded(
    exe_path: &Path,
    allow_debug_deps_parent: bool,
    embedded_bytes: Option<&[u8]>,
    cache_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(sibling) = resolve_tray_tap_dll_path_from_exe(exe_path, allow_debug_deps_parent) {
        return Some(sibling);
    }
    let bytes = embedded_bytes.filter(|b| !b.is_empty())?;
    let dir = cache_dir?;
    match materialize_embedded_tray_tap_dll_in(dir, bytes) {
        Ok(path) => Some(path),
        Err(err) => {
            crate::logger::log_warn(format!(
                "tray-tap: failed to materialize embedded tray_tap.dll in {}: {err}",
                dir.display()
            ));
            None
        }
    }
}
