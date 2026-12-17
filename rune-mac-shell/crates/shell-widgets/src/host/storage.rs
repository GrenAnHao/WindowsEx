use std::collections::{BTreeMap, HashSet};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rune_script::runtime::{VmError, VmResult};
use rune_script::{ContextError, Module};

use crate::host::context::{rune_str, to_vm_result, with_exec_ctx};

pub const WIDGET_KV_MAX_BYTES: usize = 128 * 1024;
pub const WIDGET_KV_VALUE_MAX_BYTES: usize = 16 * 1024;
const KV_WRITE_DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Default)]
struct KvInner {
    root_dir: Option<PathBuf>,
    maps: BTreeMap<String, BTreeMap<String, String>>,
    byte_sizes: BTreeMap<String, usize>,
    dirty: HashSet<String>,
    last_dirty_at: Option<Instant>,
}

/// Thread-safe per-widget persistent JSON KV store with `128 KB` quota & `250 ms` atomic writes.
pub struct WidgetKvStore {
    inner: Mutex<KvInner>,
}

impl Default for WidgetKvStore {
    fn default() -> Self { Self::in_memory() }
}

impl WidgetKvStore {
    pub fn in_memory() -> Self { Self { inner: Mutex::new(KvInner::default()) } }

    pub fn with_dir(dir: impl AsRef<Path>) -> Self {
        let root = dir.as_ref().to_path_buf();
        let _ = fs::create_dir_all(&root);
        Self { inner: Mutex::new(KvInner { root_dir: Some(root), ..KvInner::default() }) }
    }

    pub fn get_value(&self, widget_id: &str, key: &str) -> Option<String> {
        let mut inner = self.inner.lock().ok()?;
        ensure_loaded(&mut inner, widget_id);
        inner.maps.get(widget_id).and_then(|m| m.get(key)).cloned()
    }

    pub fn get_value_or_empty(&self, widget_id: &str, key: &str) -> (Option<String>, bool) {
        let Ok(mut inner) = self.inner.lock() else { return (None, false); };
        ensure_loaded(&mut inner, widget_id);
        inner.maps.get(widget_id).map_or((None, true), |m| (m.get(key).cloned(), m.is_empty()))
    }

    pub fn set_value(&self, widget_id: &str, key: &str, val: &str) -> Result<(), String> {
        if key.is_empty() || key.len() > 128 { return Err("KV key length must be 1..=128 bytes".into()); }
        if val.len() > WIDGET_KV_VALUE_MAX_BYTES { return Err(format!("KV value exceeds {WIDGET_KV_VALUE_MAX_BYTES} byte limit")); }
        let mut inner = self.inner.lock().map_err(|_| "KV lock poisoned")?;
        ensure_loaded(&mut inner, widget_id);
        let Some(map) = inner.maps.get_mut(widget_id) else { return Err("KV namespace unavailable".into()); };
        let prev = map.insert(key.into(), val.into());
        match serde_json::to_vec(map).map(|v| v.len()) {
            Ok(len) if len <= WIDGET_KV_MAX_BYTES => {
                inner.byte_sizes.insert(widget_id.into(), len);
                inner.dirty.insert(widget_id.into());
                inner.last_dirty_at = Some(Instant::now());
                Ok(())
            }
            res => {
                if let Some(old) = prev { map.insert(key.into(), old); } else { map.remove(key); }
                Err(match res { Ok(_) => format!("widget `{widget_id}` KV exceeded {WIDGET_KV_MAX_BYTES} byte cap"), Err(e) => e.to_string() })
            }
        }
    }

    pub fn remove_key(&self, widget_id: &str, key: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            ensure_loaded(&mut inner, widget_id);
            let sz = inner.maps.get_mut(widget_id).map_or(0, |m| { m.remove(key); serde_json::to_vec(m).map_or(0, |v| v.len()) });
            inner.byte_sizes.insert(widget_id.into(), sz);
            inner.dirty.insert(widget_id.into());
            inner.last_dirty_at = Some(Instant::now());
        }
    }

    pub fn clear_widget(&self, widget_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.maps.insert(widget_id.into(), BTreeMap::new());
            inner.byte_sizes.insert(widget_id.into(), 0);
            inner.dirty.remove(widget_id);
            if let Some(p) = kv_file_path(inner.root_dir.as_deref(), widget_id) { let _ = fs::remove_file(p); }
        }
    }

    pub fn purge_instance(&self, instance_id: u64) {
        let suffix = format!("__{instance_id}");
        if let Ok(mut inner) = self.inner.lock() {
            let root = inner.root_dir.clone();
            let keys: Vec<String> = inner.maps.keys().filter(|k| k.ends_with(&suffix)).cloned().collect();
            for k in keys {
                inner.maps.remove(&k); inner.byte_sizes.remove(&k); inner.dirty.remove(&k);
                if let Some(p) = kv_file_path(root.as_deref(), &k) { let _ = fs::remove_file(p); }
            }
            if let Some(dir) = root.as_deref() && let Ok(entries) = fs::read_dir(dir) {
                let json_suffix = format!("{suffix}.json");
                for entry in entries.flatten() {
                    if entry.file_name().to_string_lossy().ends_with(&json_suffix) { let _ = fs::remove_file(entry.path()); }
                }
            }
        }
    }

    pub fn bytes_used(&self, widget_id: &str) -> usize {
        self.inner.lock().ok().map_or(0, |mut g| { ensure_loaded(&mut g, widget_id); g.byte_sizes.get(widget_id).copied().unwrap_or(0) })
    }

    pub fn pending_flush_delay(&self) -> Option<Duration> {
        let inner = self.inner.lock().ok()?;
        (!inner.dirty.is_empty()).then(|| KV_WRITE_DEBOUNCE.saturating_sub(inner.last_dirty_at.map_or(KV_WRITE_DEBOUNCE, |t| t.elapsed())))
    }

    pub fn flush_if_due(&self, force: bool) {
        let Ok(mut inner) = self.inner.lock() else { return; };
        if inner.dirty.is_empty() || (!force && inner.last_dirty_at.is_some_and(|ts| ts.elapsed() < KV_WRITE_DEBOUNCE)) { return; }
        let dirty_ids: Vec<_> = inner.dirty.iter().cloned().collect();
        let mut failed_any = false;
        for wid in dirty_ids {
            let Some(path) = kv_file_path(inner.root_dir.as_deref(), &wid) else { inner.dirty.remove(&wid); continue; };
            let Some(bytes) = inner.maps.get(&wid).and_then(|m| serde_json::to_vec(m).ok()) else { inner.dirty.remove(&wid); continue; };
            let tmp = path.with_extension("json.tmp");
            match fs::write(&tmp, &bytes).and_then(|()| fs::rename(&tmp, &path)) {
                Ok(()) => { inner.dirty.remove(&wid); }
                Err(err) => { eprintln!("[shell-widgets] failed to flush KV store `{}`: {err}", path.display()); let _ = fs::remove_file(&tmp); failed_any = true; }
            }
        }
        inner.last_dirty_at = (!inner.dirty.is_empty() && failed_any).then(Instant::now);
    }
}

fn kv_file_path(root: Option<&Path>, widget_id: &str) -> Option<PathBuf> {
    let dir = root?;
    let mut sanitized = false;
    let safe: String = widget_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { sanitized = true; '_' }).collect();
    if sanitized {
        let mut h = DefaultHasher::new();
        widget_id.hash(&mut h);
        Some(dir.join(format!("{safe}_{:08x}.json", h.finish() as u32)))
    } else { Some(dir.join(format!("{safe}.json"))) }
}

fn ensure_loaded(inner: &mut KvInner, widget_id: &str) {
    if inner.maps.contains_key(widget_id) { return; }
    let parsed: BTreeMap<String, String> = kv_file_path(inner.root_dir.as_deref(), widget_id)
        .and_then(|p| fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let sz = if parsed.is_empty() { 0 } else { serde_json::to_vec(&parsed).map_or(0, |v| v.len()) };
    inner.maps.insert(widget_id.into(), parsed);
    inner.byte_sizes.insert(widget_id.into(), sz);
}

#[inline]
pub fn instance_kv_namespace(widget_id: &str, instance_id: u64) -> String { format!("{widget_id}__{instance_id}") }

fn kv_read_opt<R>(key: &str, default: R, parse: impl FnOnce(Option<String>) -> R) -> VmResult<R> {
    match with_exec_ctx(|h| -> Result<R, String> {
        h.require_permission("storage.kv")?;
        if h.kv_known_empty == Some(true) {
            return Ok(parse(None));
        }
        let (store, ns) = h.kv_parts();
        let (val, empty) = store.get_value_or_empty(ns, key);
        h.kv_known_empty = Some(empty);
        Ok(parse(val))
    }) {
        Some(res) => to_vm_result(res.map_err(VmError::panic)),
        None => VmResult::Ok(default),
    }
}

fn with_kv_ns(f: impl FnOnce(&WidgetKvStore, &str, &mut Option<bool>) -> Result<(), String>) -> VmResult<()> {
    match with_exec_ctx(|h| {
        h.require_permission("storage.kv")?;
        let mut known_empty = h.kv_known_empty;
        let res = {
            let (store, ns) = h.kv_parts();
            f(store, ns, &mut known_empty)
        };
        h.kv_known_empty = known_empty;
        res
    }) {
        Some(res) => to_vm_result(res.map_err(VmError::panic)),
        None => VmResult::Ok(()),
    }
}

pub fn install_storage_module(ctx: &mut rune_script::Context) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["storage"])?;
    m.function("get_str", |key: &str| -> VmResult<Option<String>> {
        kv_read_opt(key, None, |v| v)
    }).build()?;
    m.function("set_str", |key: &str, val: &str| -> VmResult<()> {
        with_kv_ns(|store, ns, empty| { store.set_value(ns, key, val)?; *empty = Some(false); Ok(()) })
    }).build()?;
    m.function("get_int", |key: &str, default: i64| -> VmResult<i64> {
        kv_read_opt(key, default, |v| v.and_then(|s| s.trim().parse().ok()).unwrap_or(default))
    }).build()?;
    m.function("set_int", |key: &str, val: i64| -> VmResult<()> {
        with_kv_ns(|store, ns, empty| { store.set_value(ns, key, &val.to_string())?; *empty = Some(false); Ok(()) })
    }).build()?;
    m.function("remove", |key: &str| -> VmResult<()> {
        with_kv_ns(|store, ns, empty| { store.remove_key(ns, key); *empty = None; Ok(()) })
    }).build()?;
    m.function("clear", || -> VmResult<()> {
        with_kv_ns(|store, ns, empty| { store.clear_widget(ns); *empty = Some(true); Ok(()) })
    }).build()?;
    m.function("hash_key", |text: &str| -> VmResult<rune_script::alloc::String> {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let h = text.trim().as_bytes().iter().fold(0xcbf2_9ce4_8422_2325_u64, |acc, &b| (acc ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
        let mut buf = [0u8; 20];
        buf[..4].copy_from_slice(b"t_h_");
        for i in 0..16 {
            buf[4 + i] = HEX[((h >> ((15 - i) * 4)) & 0xf) as usize];
        }
        rune_str(std::str::from_utf8(&buf).unwrap_or_default())
    }).build()?;
    ctx.install(m)
}
