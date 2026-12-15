use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use shell_widget_ir::WidgetManifest;

use crate::host::actions::HostAction;
use crate::host::log::HostLogBuffer;
use crate::host::net::SwrNetService;
use crate::host::storage::WidgetKvStore;
use crate::host::telemetry::HostTelemetrySnapshot;

/// Shared slot bound cleanly around each bounded VM invocation so compiled units never hold
/// stale snapshots across ticks.
pub type HostExecSlot = Arc<Mutex<Option<HostExecContext>>>;

/// Helper cloning the currently active [`HostExecContext`] inside native module callbacks.
pub fn current_exec_ctx(slot: &HostExecSlot) -> Option<HostExecContext> {
    slot.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Immutable snapshot wrapper + scoped capability state injected per script execution.
#[derive(Clone)]
pub struct HostExecContext {
    pub instance_id: u64,
    pub generation: u64,
    pub dev_mode: bool,
    pub manifest: Arc<WidgetManifest>,
    pub telemetry: Arc<HostTelemetrySnapshot>,
    pub settings: Arc<BTreeMap<String, String>>,
    pub actions_out: Arc<Mutex<Vec<HostAction>>>,
    pub logs: HostLogBuffer,
    pub kv_store: Arc<WidgetKvStore>,
    pub net_service: Arc<SwrNetService>,
}

impl HostExecContext {
    /// Checks permission or records a permission denial diagnostic + returns an error message.
    pub fn require_permission(&self, perm: &str) -> Result<(), String> {
        if self.manifest.permissions.iter().any(|p| p == perm) {
            return Ok(());
        }
        let msg = format!(
            "permission denied: widget `{}` did not declare `{perm}` in manifest()",
            self.manifest.id
        );
        self.logs.push_error("host.perm", msg.clone());
        Err(msg)
    }

    /// Queues a bounded host action dispatched asynchronously outside VM execution.
    pub fn queue_action(&self, action: HostAction) {
        if let Ok(mut queue) = self.actions_out.lock()
            && queue.len() < 16
        {
            queue.push(action);
        }
    }
}
