use std::collections::HashMap;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use rune_script::ContextError;
use rune_script::Module;
use rune_script::ToValue;
use rune_script::runtime::{Object, VmError, VmResult};

use crate::host::context::{HostExecSlot, current_exec_ctx};

const PHOTO_SCAN_TTL: Duration = Duration::from_secs(10);
const MAX_SCRIPT_PHOTOS: usize = 64;

#[derive(Clone)]
struct CachedPhotoMeta {
    path: String,
    title: String,
    date: String,
}

type PhotoScanCacheMap = HashMap<String, (Instant, Vec<CachedPhotoMeta>)>;

static PHOTO_SCAN_CACHE: OnceLock<Mutex<PhotoScanCacheMap>> = OnceLock::new();

/// Installs `::host::photos` exposing `list()` scoped strictly to the instance's configured
/// `"photo_dir"` setting when the widget manifest declares `"photos.folder"`.
pub fn install_photos_module(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["photos"])?;

    m.function("list", move || -> VmResult<rune_script::runtime::Vec> {
        let Some(host) = current_exec_ctx(&exec_slot) else {
            return VmResult::Ok(rune_script::runtime::Vec::new());
        };
        if let Err(err) = host.require_permission("photos.folder") {
            return VmResult::Err(VmError::panic(err));
        }
        let dir_raw = host
            .settings
            .get("photo_dir")
            .map(String::as_str)
            .unwrap_or("")
            .trim();
        let mut out = rune_script::runtime::Vec::new();
        if dir_raw.is_empty() {
            return VmResult::Ok(out);
        }
        let items = scan_photo_dir_cached(dir_raw);
        for item in items {
            let mut obj = Object::new();
            if let Ok(k) = rune_script::alloc::String::try_from("path")
                && let Ok(v) = item.path.as_str().to_value()
            {
                let _ = obj.insert(k, v);
            }
            if let Ok(k) = rune_script::alloc::String::try_from("title")
                && let Ok(v) = item.title.as_str().to_value()
            {
                let _ = obj.insert(k, v);
            }
            if let Ok(k) = rune_script::alloc::String::try_from("date")
                && let Ok(v) = item.date.as_str().to_value()
            {
                let _ = obj.insert(k, v);
            }
            if let Ok(v) = obj.to_value() {
                let _ = out.push(v);
            }
        }
        VmResult::Ok(out)
    })
    .build()?;

    ctx.install(m)
}

fn scan_photo_dir_cached(dir_raw: &str) -> Vec<CachedPhotoMeta> {
    let Ok(canon) = fs::canonicalize(Path::new(dir_raw)) else {
        return Vec::new();
    };
    if !canon.is_dir() {
        return Vec::new();
    }
    let key = canon.to_string_lossy().to_string();
    let cache = PHOTO_SCAN_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let now = Instant::now();
    if let Ok(guard) = cache.lock()
        && let Some((ts, cached)) = guard.get(&key)
        && now.duration_since(*ts) < PHOTO_SCAN_TTL
    {
        return cached.clone();
    }

    let fresh = scan_photo_dir_uncached(&canon);
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 16 {
            guard.clear();
        }
        guard.insert(key, (now, fresh.clone()));
    }
    fresh
}

fn scan_photo_dir_uncached(dir: &Path) -> Vec<CachedPhotoMeta> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    const FILE_ATTR_HIDDEN: u32 = 0x2;
    const FILE_ATTR_SYSTEM: u32 = 0x4;

    let mut scored: Vec<(u128, CachedPhotoMeta)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty()
            || name.starts_with('.')
            || name.eq_ignore_ascii_case("desktop.ini")
        {
            continue;
        }
        let path = entry.path();
        if !is_supported_photo(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() || (meta.file_attributes() & (FILE_ATTR_HIDDEN | FILE_ATTR_SYSTEM)) != 0
        {
            continue;
        }
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        let ctime_ns = meta
            .created()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        let eff_ns = mtime_ns.max(ctime_ns);
        let secs = (eff_ns / 1_000_000_000) as u64;
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&name)
            .to_string();
        let path_str = fs::canonicalize(&path)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned();
        scored.push((
            eff_ns,
            CachedPhotoMeta {
                path: path_str,
                title,
                date: format_unix_date(secs),
            },
        ));
    }

    scored.sort_by(|(ts_a, a), (ts_b, b)| {
        ts_b.cmp(ts_a)
            .then_with(|| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()))
    });
    scored.truncate(MAX_SCRIPT_PHOTOS);
    scored.into_iter().map(|(_, m)| m).collect()
}

fn is_supported_photo(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .is_some_and(|ext| {
            matches!(
                ext.as_str(),
                "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif"
            )
        })
}

fn format_unix_date(secs: u64) -> String {
    if secs == 0 {
        return "本地影集".to_string();
    }
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = y + i64::from(m <= 2);
    format!("{yr:04}-{m:02}-{d:02}")
}
