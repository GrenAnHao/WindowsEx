use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

use rune_script::ToValue;
use rune_script::runtime::{Object, Value, VmError, VmResult};
use shell_widget_ir::WidgetManifest;

use crate::host::actions::HostAction;
use crate::host::i18n::WidgetLocale;
use crate::host::log::HostLogBuffer;
use crate::host::net::SwrNetService;
use crate::host::storage::WidgetKvStore;
use crate::host::telemetry::HostTelemetrySnapshot;

pub mod read_bits {
    pub const TIME: u16 = 1 << 0;
    pub const SYS_METRICS: u16 = 1 << 1;
    pub const BATTERIES: u16 = 1 << 2;
    pub const MEDIA: u16 = 1 << 3;
    pub const AUDIO: u16 = 1 << 4;
    pub const CLIPBOARD: u16 = 1 << 5;
}

pub struct HostExecContext {
    pub instance_id: u64,
    pub generation: u64,
    pub dev_mode: bool,
    pub manifest: Arc<WidgetManifest>,
    pub telemetry: Arc<HostTelemetrySnapshot>,
    pub settings: Arc<BTreeMap<String, String>>,
    pub actions_out: Vec<HostAction>,
    pub logs: HostLogBuffer,
    pub kv_store: Arc<WidgetKvStore>,
    pub net_service: Arc<SwrNetService>,
    pub read_mask: u16,
    pub locale: WidgetLocale,
    pub kv_namespace: Option<String>,
    pub kv_known_empty: Option<bool>,
    pub perm_mask: u16,
    pub dsl_arena: crate::dsl::DslArena,
}

#[inline]
pub fn perm_bit(perm: &str) -> u16 {
    match perm {
        "time" => 1 << 0,
        "sys.metrics" => 1 << 1,
        "audio.control" => 1 << 2,
        "media.control" => 1 << 3,
        "deep_link" => 1 << 4,
        "clipboard.summary" => 1 << 5,
        "net.http" => 1 << 6,
        "storage.kv" => 1 << 7,
        "compute" => 1 << 8,
        "photos.folder" => 1 << 9,
        _ => 0,
    }
}

pub fn compute_perm_mask(perms: &[String]) -> u16 {
    perms.iter().fold(0u16, |acc, p| acc | perm_bit(p))
}

impl HostExecContext {
    #[inline]
    pub fn require_permission(&mut self, perm: &str) -> Result<(), String> {
        let bit = perm_bit(perm);
        if (bit != 0 && (self.perm_mask & bit) != 0)
            || (bit == 0 && self.manifest.permissions.iter().any(|p| p == perm))
        {
            return Ok(());
        }
        let msg = format!("permission denied: widget `{}` did not declare `{perm}` in manifest()", self.manifest.id);
        self.logs.push_error("host.perm", msg.clone());
        Err(msg)
    }

    #[inline]
    pub fn mark_read(&mut self, bit: u16) { self.read_mask |= bit; }

    #[inline]
    pub fn queue_action(&mut self, action: HostAction) {
        if self.actions_out.len() < 16 { self.actions_out.push(action); }
    }

    #[inline]
    pub(crate) fn kv_parts(&mut self) -> (&Arc<WidgetKvStore>, &str) {
        let inst_id = self.instance_id;
        let wid = &self.manifest.id;
        let ns = self.kv_namespace.get_or_insert_with(|| format!("{wid}__{inst_id}"));
        (&self.kv_store, ns.as_str())
    }
}

thread_local! {
    static TLS_EXEC_CTX: RefCell<Option<HostExecContext>> = const { RefCell::new(None) };
    static TLS_FALLBACK_LOG: RefCell<Option<HostLogBuffer>> = const { RefCell::new(None) };
}

pub struct ExecCtxGuard {
    prev: Option<HostExecContext>,
}

impl ExecCtxGuard {
    pub fn push(ctx: HostExecContext) -> Self {
        Self { prev: TLS_EXEC_CTX.with_borrow_mut(|slot| slot.replace(ctx)) }
    }

    pub fn take_result_and_restore(mut self) -> (u16, Vec<HostAction>, crate::dsl::DslArena) {
        let out = TLS_EXEC_CTX.with_borrow_mut(|slot| {
            std::mem::replace(slot, self.prev.take()).map_or_else(|| (0, Vec::new(), crate::dsl::DslArena::default()), |c| (c.read_mask, c.actions_out, c.dsl_arena))
        });
        std::mem::forget(self);
        out
    }
}

impl Drop for ExecCtxGuard {
    fn drop(&mut self) { TLS_EXEC_CTX.with_borrow_mut(|slot| *slot = self.prev.take()); }
}

pub(crate) struct FallbackLogGuard {
    prev: Option<HostLogBuffer>,
}

impl FallbackLogGuard {
    pub(crate) fn push(log: Option<HostLogBuffer>) -> Self {
        Self { prev: TLS_FALLBACK_LOG.with_borrow_mut(|slot| std::mem::replace(slot, log)) }
    }
}

impl Drop for FallbackLogGuard {
    fn drop(&mut self) { TLS_FALLBACK_LOG.with_borrow_mut(|slot| *slot = self.prev.take()); }
}

#[inline]
pub fn with_exec_ctx<R>(f: impl FnOnce(&mut HostExecContext) -> R) -> Option<R> {
    TLS_EXEC_CTX.with_borrow_mut(|slot| slot.as_mut().map(f))
}

#[inline]
pub(crate) fn fallback_log_clone() -> Option<HostLogBuffer> {
    TLS_FALLBACK_LOG.with_borrow(|slot| slot.clone())
}

#[inline]
pub(crate) fn obj_insert<V: ToValue>(obj: &mut Object, key: &str, val: V) -> Result<(), VmError> {
    let k = rune_script::alloc::String::try_from(key).map_err(|_| VmError::panic("alloc limit exceeded"))?;
    let v = val.to_value().map_err(|_| VmError::panic("alloc limit exceeded"))?;
    obj.insert(k, v).map(|_| ()).map_err(|_| VmError::panic("alloc limit exceeded"))
}

macro_rules! rune_obj {
    ($($k:expr => $v:expr),* $(,)?) => {{
        const CAP: usize = 0 $(+ { let _ = $k; 1usize })*;
        let mut obj = rune_script::runtime::Object::with_capacity(CAP)
            .map_err(|_| rune_script::runtime::VmError::panic("alloc limit exceeded"))?;
        $(crate::host::context::obj_insert(&mut obj, $k, $v)?;)*
        Ok::<rune_script::runtime::Object, rune_script::runtime::VmError>(obj)
    }};
}
pub(crate) use rune_obj;

#[inline]
pub(crate) fn to_vm_result<T>(res: Result<T, VmError>) -> VmResult<T> {
    match res { Ok(v) => VmResult::Ok(v), Err(e) => VmResult::Err(e) }
}

#[inline]
pub(crate) fn obj_with_ctx(f: impl FnOnce(&mut HostExecContext) -> Result<Object, VmError>) -> VmResult<Object> {
    to_vm_result(with_exec_ctx(f).unwrap_or_else(|| Ok(Object::new())))
}

#[inline]
pub(crate) fn vec_push_val<V: ToValue>(vec: &mut rune_script::runtime::Vec, val: V) -> Result<(), VmError> {
    let v = val.to_value().map_err(|_| VmError::panic("alloc limit exceeded"))?;
    vec.push(v).map_err(|_| VmError::panic("alloc limit exceeded"))
}

#[inline]
pub(crate) fn rune_str(s: &str) -> VmResult<rune_script::alloc::String> {
    to_vm_result(rune_script::alloc::String::try_from(s).map_err(|_| VmError::panic("alloc limit exceeded")))
}

#[allow(unused)]
#[inline]
pub(crate) fn val_of<V: ToValue>(v: V) -> Result<Value, VmError> {
    v.to_value().map_err(|_| VmError::panic("alloc limit exceeded"))
}
