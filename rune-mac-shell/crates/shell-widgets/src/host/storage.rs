use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rune_script::runtime::{VmError, VmResult};
use rune_script::{ContextError, Module};

use crate::host::context::{HostExecSlot, current_exec_ctx};

/// Hard storage limit per widget (`128 KB`).
pub const WIDGET_KV_MAX_BYTES: usize = 128 * 1024;
/// Hard size limit for any single JSON value (`16 KB`).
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
    fn default() -> Self {
        Self::in_memory()
    }
}

impl WidgetKvStore {
    /// Creates an in-memory KV store (for tests and offline CLI).
    pub fn in_memory() -> Self {
        Self {
            inner: Mutex::new(KvInner::default()),
        }
    }

    /// Creates a persistent KV store rooted at `dir`.
    pub fn with_dir(dir: impl AsRef<Path>) -> Self {
        let root = dir.as_ref().to_path_buf();
        let _ = fs::create_dir_all(&root);
        Self {
            inner: Mutex::new(KvInner {
                root_dir: Some(root),
                ..KvInner::default()
            }),
        }
    }

    /// Reads a UTF-8 JSON value string for `(widget_id, key)`.
    pub fn get_value(&self, widget_id: &str, key: &str) -> Option<String> {
        let mut inner = self.inner.lock().ok()?;
        ensure_loaded(&mut inner, widget_id);
        inner.maps.get(widget_id).and_then(|m| m.get(key)).cloned()
    }

    /// Writes a JSON/string value respecting the `16 KB` value cap and `128 KB` widget quota.
    pub fn set_value(&self, widget_id: &str, key: &str, val: &str) -> Result<(), String> {
        if key.is_empty() || key.len() > 128 {
            return Err("KV key length must be 1..=128 bytes".to_string());
        }
        if val.len() > WIDGET_KV_VALUE_MAX_BYTES {
            return Err(format!("KV value exceeds {WIDGET_KV_VALUE_MAX_BYTES} byte limit"));
        }
        let mut inner = self.inner.lock().map_err(|_| "KV lock poisoned")?;
        ensure_loaded(&mut inner, widget_id);

        let mut candidate = inner.maps.get(widget_id).cloned().unwrap_or_default();
        candidate.insert(key.to_string(), val.to_string());
        let encoded = serde_json::to_vec(&candidate).map_err(|e| e.to_string())?;
        if encoded.len() > WIDGET_KV_MAX_BYTES {
            return Err(format!("widget `{widget_id}` KV exceeded {WIDGET_KV_MAX_BYTES} byte cap"));
        }

        inner.maps.insert(widget_id.to_string(), candidate);
        inner.byte_sizes.insert(widget_id.to_string(), encoded.len());
        inner.dirty.insert(widget_id.to_string());
        inner.last_dirty_at = Some(Instant::now());
        Ok(())
    }

    /// Deletes a key from `(widget_id)`.
    pub fn remove_key(&self, widget_id: &str, key: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            ensure_loaded(&mut inner, widget_id);
            let new_size = if let Some(m) = inner.maps.get_mut(widget_id) {
                m.remove(key);
                serde_json::to_vec(m).map(|v| v.len()).unwrap_or(0)
            } else {
                0
            };
            inner.byte_sizes.insert(widget_id.to_string(), new_size);
            inner.dirty.insert(widget_id.to_string());
            inner.last_dirty_at = Some(Instant::now());
        }
    }

    /// Clears all persisted KV entries for `widget_id` (used by Dev Mode `Clear KV`).
    pub fn clear_widget(&self, widget_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.maps.insert(widget_id.to_string(), BTreeMap::new());
            inner.byte_sizes.insert(widget_id.to_string(), 0);
            inner.dirty.remove(widget_id);
            if let Some(path) = kv_file_path(inner.root_dir.as_deref(), widget_id) {
                let _ = fs::remove_file(path);
            }
        }
    }

    /// Current serialized byte footprint for `widget_id`.
    pub fn bytes_used(&self, widget_id: &str) -> usize {
        if let Ok(mut inner) = self.inner.lock() {
            ensure_loaded(&mut inner, widget_id);
            return inner.byte_sizes.get(widget_id).copied().unwrap_or(0);
        }
        0
    }

    /// Returns remaining debounce time if any dirty KV entries are queued for flush.
    pub fn pending_flush_delay(&self) -> Option<Duration> {
        let inner = self.inner.lock().ok()?;
        if inner.dirty.is_empty() {
            return None;
        }
        let elapsed = inner.last_dirty_at.map_or(KV_WRITE_DEBOUNCE, |t| t.elapsed());
        Some(KV_WRITE_DEBOUNCE.saturating_sub(elapsed))
    }

    /// Flushes dirty KV files atomically (`tmp + rename`) once `250 ms` debounce elapses.
    pub fn flush_if_due(&self, force: bool) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        if inner.dirty.is_empty() {
            return;
        }
        if !force
            && let Some(ts) = inner.last_dirty_at
            && ts.elapsed() < KV_WRITE_DEBOUNCE
        {
            return;
        }
        let dirty_ids: Vec<String> = inner.dirty.iter().cloned().collect();
        let mut failed_any = false;
        for wid in dirty_ids {
            let Some(path) = kv_file_path(inner.root_dir.as_deref(), &wid) else {
                inner.dirty.remove(&wid);
                continue;
            };
            let Some(map) = inner.maps.get(&wid) else {
                inner.dirty.remove(&wid);
                continue;
            };
            let Ok(bytes) = serde_json::to_vec_pretty(map) else {
                inner.dirty.remove(&wid);
                continue;
            };
            let tmp = path.with_extension("json.tmp");
            match fs::write(&tmp, &bytes).and_then(|()| fs::rename(&tmp, &path)) {
                Ok(()) => {
                    inner.dirty.remove(&wid);
                }
                Err(err) => {
                    eprintln!(
                        "[shell-widgets] failed to flush KV store `{}`: {err}",
                        path.display()
                    );
                    let _ = fs::remove_file(&tmp);
                    failed_any = true;
                }
            }
        }
        if inner.dirty.is_empty() {
            inner.last_dirty_at = None;
        } else if failed_any {
            inner.last_dirty_at = Some(Instant::now());
        }
    }
}

fn kv_file_path(root: Option<&Path>, widget_id: &str) -> Option<PathBuf> {
    let dir = root?;
    let safe: String = widget_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    Some(dir.join(format!("{safe}.json")))
}

fn ensure_loaded(inner: &mut KvInner, widget_id: &str) {
    if inner.maps.contains_key(widget_id) {
        return;
    }
    let Some(path) = kv_file_path(inner.root_dir.as_deref(), widget_id) else {
        inner.maps.insert(widget_id.to_string(), BTreeMap::new());
        inner.byte_sizes.insert(widget_id.to_string(), 0);
        return;
    };
    let parsed: BTreeMap<String, String> = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let size = if parsed.is_empty() {
        0
    } else {
        serde_json::to_vec(&parsed).map(|v| v.len()).unwrap_or(0)
    };
    inner.maps.insert(widget_id.to_string(), parsed);
    inner.byte_sizes.insert(widget_id.to_string(), size);
}

/// Returns the instance-isolated KV storage namespace for `(widget_id, instance_id)`.
#[inline]
pub fn instance_kv_namespace(widget_id: &str, instance_id: u64) -> String {
    format!("{widget_id}__{instance_id}")
}

/// Installs `::host::storage::{get_str, set_str, remove, clear}` gated on `"storage.kv"`.
pub fn install_storage_module(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["storage"])?;

    let c_get = exec_slot.clone();
    m.function("get_str", move |key: &str| -> VmResult<Option<String>> {
        let Some(host) = current_exec_ctx(&c_get) else {
            return VmResult::Ok(None);
        };
        if let Err(err) = host.require_permission("storage.kv") {
            return VmResult::Err(VmError::panic(err));
        }
        let ns = instance_kv_namespace(&host.manifest.id, host.instance_id);
        VmResult::Ok(host.kv_store.get_value(&ns, key))
    })
    .build()?;

    let c_set = exec_slot.clone();
    m.function("set_str", move |key: &str, val: &str| -> VmResult<()> {
        let Some(host) = current_exec_ctx(&c_set) else {
            return VmResult::Ok(());
        };
        if let Err(err) = host.require_permission("storage.kv") {
            return VmResult::Err(VmError::panic(err));
        }
        let ns = instance_kv_namespace(&host.manifest.id, host.instance_id);
        if let Err(err) = host.kv_store.set_value(&ns, key, val) {
            return VmResult::Err(VmError::panic(err));
        }
        VmResult::Ok(())
    })
    .build()?;

    let c_rm = exec_slot.clone();
    m.function("remove", move |key: &str| -> VmResult<()> {
        let Some(host) = current_exec_ctx(&c_rm) else {
            return VmResult::Ok(());
        };
        if let Err(err) = host.require_permission("storage.kv") {
            return VmResult::Err(VmError::panic(err));
        }
        let ns = instance_kv_namespace(&host.manifest.id, host.instance_id);
        host.kv_store.remove_key(&ns, key);
        VmResult::Ok(())
    })
    .build()?;

    m.function("clear", move || -> VmResult<()> {
        let Some(host) = current_exec_ctx(&exec_slot) else {
            return VmResult::Ok(());
        };
        if let Err(err) = host.require_permission("storage.kv") {
            return VmResult::Err(VmError::panic(err));
        }
        let ns = instance_kv_namespace(&host.manifest.id, host.instance_id);
        host.kv_store.clear_widget(&ns);
        VmResult::Ok(())
    })
    .build()?;

    ctx.install(m)
}
