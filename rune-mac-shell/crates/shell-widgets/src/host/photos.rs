use std::collections::HashMap;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use rune_script::runtime::VmResult;
use rune_script::{ContextError, Module};

use crate::host::context::{rune_obj, to_vm_result, vec_push_val, with_exec_ctx};
use crate::host::i18n::format_unix_date_local;

const PHOTO_SCAN_TTL: Duration = Duration::from_secs(10);
const MAX_SCRIPT_PHOTOS: usize = 64;

#[derive(Clone)]
struct CachedPhotoMeta {
    path: String,
    title: String,
    date: String,
}

type PhotoScanCache = HashMap<String, (Instant, Vec<CachedPhotoMeta>)>;
static PHOTO_SCAN_CACHE: OnceLock<Mutex<PhotoScanCache>> = OnceLock::new();

/// Installs `::host::photos` exposing `list()` scoped strictly to the instance's configured `"photo_dir"`.
pub fn install_photos_module(ctx: &mut rune_script::Context) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["photos"])?;
    m.function("list", || -> VmResult<rune_script::runtime::Vec> {
        to_vm_result((|| -> Result<rune_script::runtime::Vec, rune_script::runtime::VmError> {
            let mut out = rune_script::runtime::Vec::new();
            let dir_utc = with_exec_ctx(|h| -> Result<Option<(String, i32)>, rune_script::runtime::VmError> {
                h.require_permission("photos.folder").map_err(rune_script::runtime::VmError::panic)?;
                let dir = h.settings.get("photo_dir").map(String::as_str).unwrap_or("").trim();
                Ok((!dir.is_empty()).then(|| (dir.to_string(), h.telemetry.local_utc_offset_secs)))
            });
            let Some((dir_raw, utc_offset)) = dir_utc.transpose()?.flatten() else { return Ok(out); };
            for item in scan_photo_dir_cached(&dir_raw, utc_offset) {
                let obj = rune_obj!("path" => item.path.as_str(), "title" => item.title.as_str(), "date" => item.date.as_str())?;
                vec_push_val(&mut out, obj)?;
            }
            Ok(out)
        })())
    }).build()?;
    ctx.install(m)
}

fn scan_photo_dir_cached(dir_raw: &str, utc_offset_secs: i32) -> Vec<CachedPhotoMeta> {
    let cache = PHOTO_SCAN_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let (now, key) = (Instant::now(), format!("{dir_raw}|{utc_offset_secs}"));
    if let Ok(g) = cache.lock() && let Some((ts, cached)) = g.get(&key) && now.duration_since(*ts) < PHOTO_SCAN_TTL {
        return cached.clone();
    }
    let Ok(canon) = fs::canonicalize(Path::new(dir_raw)) else { return Vec::new(); };
    if !canon.is_dir() { return Vec::new(); }
    let fresh = scan_photo_dir_uncached(&canon, utc_offset_secs);
    if let Ok(mut g) = cache.lock() {
        if g.len() >= 16 { g.clear(); }
        g.insert(key, (now, fresh.clone()));
    }
    fresh
}

fn scan_photo_dir_uncached(dir: &Path, utc_offset_secs: i32) -> Vec<CachedPhotoMeta> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new(); };
    let mut scored = Vec::new();
    let ts_ns = |r: std::io::Result<std::time::SystemTime>| r.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() || name.starts_with('.') || name.eq_ignore_ascii_case("desktop.ini") { continue; }
        let path = entry.path();
        if !path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["jpg", "jpeg", "png", "webp", "bmp", "gif"].iter().any(|x| e.eq_ignore_ascii_case(x))) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue; };
        if !meta.is_file() || (meta.file_attributes() & 0x6) != 0 { continue; }
        let eff_ns = ts_ns(meta.modified()).max(ts_ns(meta.created()));
        let title = path.file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or(&name).to_string();
        scored.push((eff_ns, CachedPhotoMeta {
            path: fs::canonicalize(&path).unwrap_or(path).to_string_lossy().into_owned(),
            title,
            date: format_unix_date_local((eff_ns / 1_000_000_000) as u64, utc_offset_secs),
        }));
    }
    scored.sort_by(|(ta, a), (tb, b)| tb.cmp(ta).then_with(|| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase())));
    scored.truncate(MAX_SCRIPT_PHOTOS);
    scored.into_iter().map(|(_, m)| m).collect()
}
