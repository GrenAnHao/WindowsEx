use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use shell_widget_ir::{
    CallbackToken, WidgetCompileError, WidgetDevOverride, WidgetDevSnapshot, WidgetHealthState,
    WidgetManifest, WidgetSize, WidgetStressKind, WidgetTree,
};

use crate::builtins::find_builtin_source;
use crate::compiler::{CompiledWidget, compile_widget_source};
use crate::host::{HostAction, HostLogBuffer, HostTelemetrySnapshot, SwrNetService, WidgetKvStore};
use crate::sandbox::{SandboxEvalRequest, eval_widget_sandboxed};

const HOT_RELOAD_DEBOUNCE: Duration = Duration::from_millis(100);
const KV_FLUSH_POLL: Duration = Duration::from_millis(250);

/// Registration spec for mounting one widget instance on `widget-worker`.
#[derive(Clone, Debug)]
pub struct WidgetMountSpec {
    pub instance_id: u64,
    pub widget_id: String,
    pub script_path: PathBuf,
    pub size: WidgetSize,
    pub settings: BTreeMap<String, String>,
}

/// Commands dispatched non-blockingly from `shell-app` UI to `widget-worker`.
pub enum WidgetCommand {
    Mount(WidgetMountSpec),
    Unmount(u64),
    Resize { instance_id: u64, size: WidgetSize },
    UpdateSettings {
        instance_id: u64,
        settings: BTreeMap<String, String>,
    },
    InvokeCallback(CallbackToken),
    UpdateTelemetry(Arc<HostTelemetrySnapshot>),
    ForceReloadAll,
    ForceReloadInstance(u64),
    SingleStepTick(u64),
    ClearKv(String),
    SetDevMode(bool),
    ApplyOverride {
        instance_id: u64,
        override_cfg: WidgetDevOverride,
    },
    InjectStress {
        instance_id: u64,
        kind: WidgetStressKind,
    },
    Shutdown,
}

/// Per-instance evaluation result published to `shell-app`.
#[derive(Clone, Debug)]
pub struct WidgetInstanceUpdate {
    pub instance_id: u64,
    pub generation: u64,
    pub size: WidgetSize,
    pub manifest: Option<WidgetManifest>,
    pub tree: Option<WidgetTree>,
    pub health: WidgetHealthState,
    pub actions: Vec<HostAction>,
    pub dev_snapshot: Option<WidgetDevSnapshot>,
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
struct ScheduledWake {
    deadline: Instant,
    instance_id: u64,
    seq: u64,
}

struct InstanceSlot {
    spec: WidgetMountSpec,
    settings_arc: Arc<BTreeMap<String, String>>,
    generation: u64,
    wake_seq: u64,
    compiled: Option<CompiledWidget>,
    compile_errors: Vec<WidgetCompileError>,
    logs: HostLogBuffer,
    dev_override: WidgetDevOverride,
    last_health: WidgetHealthState,
    last_eval_at: Instant,
    last_refresh_secs: u64,
}

/// Handle controlling the single `widget-worker` event-driven scheduler & hot-reload thread.
pub struct WidgetRuntimeHandle {
    tx: mpsc::Sender<WidgetCommand>,
    net_service: Arc<SwrNetService>,
    _watcher: Option<RecommendedWatcher>,
    join_handle: Mutex<Option<JoinHandle<()>>>,
}

impl WidgetRuntimeHandle {
    /// Spawns `widget-worker` and optional `notify` watcher on `scripts_dir`.
    pub fn start(
        scripts_dir: PathBuf,
        kv_dir: PathBuf,
        dev_mode: bool,
        on_update: Arc<dyn Fn(Vec<WidgetInstanceUpdate>) + Send + Sync>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<WidgetCommand>();
        let tx_net = tx.clone();
        let net_service = Arc::new(SwrNetService::start(Arc::new(move |instance_id| {
            let _ = tx_net.send(WidgetCommand::SingleStepTick(instance_id));
        })));

        let watcher = start_scripts_watcher(&scripts_dir, tx.clone());
        let net_w = Arc::clone(&net_service);
        let kv_store = Arc::new(WidgetKvStore::with_dir(kv_dir));

        let join_handle = thread::Builder::new()
            .name("widget-worker".to_string())
            .spawn(move || {
                run_worker_loop(rx, net_w, kv_store, dev_mode, on_update);
            })
            .ok();

        Self {
            tx,
            net_service,
            _watcher: watcher,
            join_handle: Mutex::new(join_handle),
        }
    }

    /// Sends a command to `widget-worker` without blocking the caller.
    pub fn send(&self, cmd: WidgetCommand) {
        let _ = self.tx.send(cmd);
    }

    /// Exposes the shared non-blocking SWR network cache (used by tests & audits).
    pub fn net_service(&self) -> &Arc<SwrNetService> {
        &self.net_service
    }

    /// Stops watcher, `widget-net-io`, and `widget-worker` cleanly.
    pub fn shutdown(&self) {
        let _ = self.tx.send(WidgetCommand::Shutdown);
        self.net_service.shutdown();
        if let Ok(mut guard) = self.join_handle.lock()
            && let Some(join_handle) = guard.take()
        {
            let _ = join_handle.join();
        }
    }
}

impl Drop for WidgetRuntimeHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn start_scripts_watcher(
    scripts_dir: &PathBuf,
    tx: mpsc::Sender<WidgetCommand>,
) -> Option<RecommendedWatcher> {
    let _ = fs::create_dir_all(scripts_dir);
    let pending_tx = tx;
    let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
        if let Ok(event) = res
            && event
                .paths
                .iter()
                .any(|p| p.extension().is_some_and(|e| e == "rn"))
        {
            let _ = pending_tx.send(WidgetCommand::ForceReloadAll);
        }
    })
    .ok()?;
    let _ = watcher.watch(scripts_dir, RecursiveMode::NonRecursive);
    Some(watcher)
}

struct WorkerState {
    dev_mode: bool,
    telemetry: Arc<HostTelemetrySnapshot>,
    kv_store: Arc<WidgetKvStore>,
    net_service: Arc<SwrNetService>,
    instances: HashMap<u64, InstanceSlot>,
    wake_heap: BinaryHeap<Reverse<ScheduledWake>>,
    next_wake_seq: u64,
    last_reload_at: Option<Instant>,
    pending_reload_paths: HashSet<PathBuf>,
    on_update: Arc<dyn Fn(Vec<WidgetInstanceUpdate>) + Send + Sync>,
}

fn run_worker_loop(
    rx: mpsc::Receiver<WidgetCommand>,
    net_service: Arc<SwrNetService>,
    kv_store: Arc<WidgetKvStore>,
    dev_mode: bool,
    on_update: Arc<dyn Fn(Vec<WidgetInstanceUpdate>) + Send + Sync>,
) {
    let mut state = WorkerState {
        dev_mode,
        telemetry: Arc::new(HostTelemetrySnapshot::default()),
        kv_store,
        net_service,
        instances: HashMap::new(),
        wake_heap: BinaryHeap::new(),
        next_wake_seq: 1,
        last_reload_at: None,
        pending_reload_paths: HashSet::new(),
        on_update,
    };

    loop {
        let timeout = next_sleep_duration(&state);
        let first_cmd = match timeout {
            Some(dur) => match rx.recv_timeout(dur) {
                Ok(cmd) => Some(cmd),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => break,
            },
        };

        let mut batch = Vec::new();
        let mut should_stop = false;
        if let Some(cmd) = first_cmd {
            should_stop |= process_command(&mut state, cmd, &mut batch);
        }
        while !should_stop {
            let Ok(cmd) = rx.try_recv() else {
                break;
            };
            should_stop |= process_command(&mut state, cmd, &mut batch);
        }

        if let Some(ts) = state.last_reload_at
            && ts.elapsed() >= HOT_RELOAD_DEBOUNCE
        {
            state.last_reload_at = None;
            let _ = state.pending_reload_paths.drain();
            reload_all_instances(&mut state, &mut batch);
        }

        drain_due_wakes(&mut state, &mut batch);
        state.kv_store.flush_if_due(should_stop);

        if !batch.is_empty() {
            (state.on_update)(batch);
        }
        if should_stop {
            break;
        }
    }
    state.kv_store.flush_if_due(true);
}

fn next_sleep_duration(state: &WorkerState) -> Option<Duration> {
    let mut earliest: Option<Duration> = None;
    let now = Instant::now();
    if let Some(Reverse(head)) = state.wake_heap.peek() {
        earliest = Some(head.deadline.saturating_duration_since(now));
    }
    if let Some(ts) = state.last_reload_at {
        let rem = HOT_RELOAD_DEBOUNCE.saturating_sub(ts.elapsed());
        earliest = Some(earliest.map_or(rem, |d| d.min(rem)));
    }
    if let Some(delay) = state.kv_store.pending_flush_delay() {
        earliest = Some(earliest.map_or(delay, |d| d.min(delay)));
    }
    earliest.map(|d| d.min(KV_FLUSH_POLL))
}

fn process_command(
    state: &mut WorkerState,
    cmd: WidgetCommand,
    batch: &mut Vec<WidgetInstanceUpdate>,
) -> bool {
    match cmd {
        WidgetCommand::Shutdown => return true,
        WidgetCommand::Mount(spec) => {
            mount_instance(state, spec, batch);
        }
        WidgetCommand::Unmount(id) => {
            state.instances.remove(&id);
        }
        WidgetCommand::Resize { instance_id, size } => {
            resize_or_update_slot_settings(state, instance_id, Some(size), None, batch);
        }
        WidgetCommand::UpdateSettings {
            instance_id,
            settings,
        } => {
            resize_or_update_slot_settings(state, instance_id, None, Some(settings), batch);
        }
        WidgetCommand::InvokeCallback(token) => {
            handle_callback(state, &token, batch);
        }
        WidgetCommand::UpdateTelemetry(tel) => {
            handle_update_telemetry_tick(state, tel, batch);
        }
        WidgetCommand::ForceReloadAll => {
            state.last_reload_at = Some(Instant::now());
        }
        WidgetCommand::ForceReloadInstance(id) => {
            reload_single_instance(state, id, batch);
        }
        WidgetCommand::SingleStepTick(id) => {
            if let Some(slot) = state.instances.get_mut(&id) {
                let upd = evaluate_slot(
                    id,
                    slot,
                    state.dev_mode,
                    None,
                    None,
                    &state.telemetry,
                    &state.kv_store,
                    &state.net_service,
                    &mut state.wake_heap,
                    &mut state.next_wake_seq,
                );
                batch.push(upd);
            }
        }
        WidgetCommand::ClearKv(widget_id) => {
            state.kv_store.clear_widget(&widget_id);
            let ids: Vec<u64> = state
                .instances
                .iter()
                .filter(|(_, s)| s.spec.widget_id == widget_id)
                .map(|(id, _)| *id)
                .collect();
            for id in ids {
                if let Some(slot) = state.instances.get_mut(&id) {
                    slot.logs.push_info("dev", format!("KV cleared for `{widget_id}`"));
                    let upd = evaluate_slot(
                        id,
                        slot,
                        state.dev_mode,
                        None,
                        None,
                        &state.telemetry,
                        &state.kv_store,
                        &state.net_service,
                        &mut state.wake_heap,
                        &mut state.next_wake_seq,
                    );
                    batch.push(upd);
                }
            }
        }
        WidgetCommand::SetDevMode(enabled) => {
            if state.dev_mode != enabled {
                state.dev_mode = enabled;
                for slot in state.instances.values_mut() {
                    slot.logs.set_enabled(enabled);
                }
                reload_all_instances(state, batch);
            }
        }
        WidgetCommand::ApplyOverride {
            instance_id,
            override_cfg,
        } => {
            if let Some(slot) = state.instances.get_mut(&instance_id) {
                slot.dev_override = override_cfg;
                let upd = evaluate_slot(
                    instance_id,
                    slot,
                    state.dev_mode,
                    None,
                    None,
                    &state.telemetry,
                    &state.kv_store,
                    &state.net_service,
                    &mut state.wake_heap,
                    &mut state.next_wake_seq,
                );
                batch.push(upd);
            }
        }
        WidgetCommand::InjectStress { instance_id, kind } => {
            if let Some(slot) = state.instances.get_mut(&instance_id) {
                let upd = evaluate_slot(
                    instance_id,
                    slot,
                    state.dev_mode,
                    None,
                    Some(kind),
                    &state.telemetry,
                    &state.kv_store,
                    &state.net_service,
                    &mut state.wake_heap,
                    &mut state.next_wake_seq,
                );
                batch.push(upd);
            }
        }
    }
    false
}

fn resize_or_update_slot_settings(
    state: &mut WorkerState,
    instance_id: u64,
    new_size: Option<WidgetSize>,
    new_settings: Option<BTreeMap<String, String>>,
    batch: &mut Vec<WidgetInstanceUpdate>,
) {
    let Some(slot) = state.instances.get_mut(&instance_id) else {
        return;
    };
    if let Some(sz) = new_size {
        slot.spec.size = sz;
    }
    if let Some(cfg) = new_settings {
        slot.spec.settings = cfg.clone();
        slot.settings_arc = Arc::new(cfg);
    }
    let upd = evaluate_slot(
        instance_id,
        slot,
        state.dev_mode,
        None,
        None,
        &state.telemetry,
        &state.kv_store,
        &state.net_service,
        &mut state.wake_heap,
        &mut state.next_wake_seq,
    );
    batch.push(upd);
}

fn handle_update_telemetry_tick(
    state: &mut WorkerState,
    tel: Arc<HostTelemetrySnapshot>,
    batch: &mut Vec<WidgetInstanceUpdate>,
) {
    let locale_changed = state.telemetry.locale != tel.locale;
    state.telemetry = tel;
    let now = Instant::now();
    let ids_to_tick: Vec<u64> = state
        .instances
        .iter()
        .filter_map(|(&id, slot)| {
            if locale_changed {
                return Some(id);
            }
            let compiled = slot.compiled.as_ref()?;
            let wants_live_tel = compiled.manifest.permissions.iter().any(|p| {
                p == "sys.metrics" || p == "media.playback" || p == "clipboard.summary"
            }) || (slot.last_refresh_secs <= 2
                && compiled.manifest.permissions.iter().any(|p| p == "time"));
            let cadence = Duration::from_secs(slot.last_refresh_secs.clamp(1, 5))
                .saturating_sub(Duration::from_millis(120));
            (wants_live_tel && now.duration_since(slot.last_eval_at) >= cadence).then_some(id)
        })
        .collect();
    for id in ids_to_tick {
        if let Some(slot) = state.instances.get_mut(&id) {
            let upd = evaluate_slot(
                id,
                slot,
                state.dev_mode,
                None,
                None,
                &state.telemetry,
                &state.kv_store,
                &state.net_service,
                &mut state.wake_heap,
                &mut state.next_wake_seq,
            );
            batch.push(upd);
        }
    }
}

fn mount_instance(
    state: &mut WorkerState,
    spec: WidgetMountSpec,
    batch: &mut Vec<WidgetInstanceUpdate>,
) {
    let logs = HostLogBuffer::new(state.dev_mode);
    let settings_arc = Arc::new(spec.settings.clone());
    let mut slot = InstanceSlot {
        spec,
        settings_arc,
        generation: 1,
        wake_seq: 0,
        compiled: None,
        compile_errors: Vec::new(),
        logs,
        dev_override: WidgetDevOverride::default(),
        last_health: WidgetHealthState::Ok { render_us: 0 },
        last_eval_at: Instant::now() - Duration::from_secs(60),
        last_refresh_secs: 60,
    };
    compile_slot(&mut slot, state.dev_mode);
    let id = slot.spec.instance_id;
    let upd = evaluate_slot(
        id,
        &mut slot,
        state.dev_mode,
        None,
        None,
        &state.telemetry,
        &state.kv_store,
        &state.net_service,
        &mut state.wake_heap,
        &mut state.next_wake_seq,
    );
    state.instances.insert(id, slot);
    batch.push(upd);
}

fn handle_callback(
    state: &mut WorkerState,
    token: &CallbackToken,
    batch: &mut Vec<WidgetInstanceUpdate>,
) {
    let Some(slot) = state.instances.get_mut(&token.instance_id) else {
        return;
    };
    if slot.generation != token.generation {
        slot.logs.push_warn(
            "callback",
            format!(
                "dropped stale CallbackToken `{}` (gen {} != {})",
                token.slot_id, token.generation, slot.generation
            ),
        );
        return;
    }
    slot.logs
        .push_info("callback", format!("on_action(`{}`)", token.slot_id));
    let upd = evaluate_slot(
        token.instance_id,
        slot,
        state.dev_mode,
        Some(token.slot_id.as_str()),
        None,
        &state.telemetry,
        &state.kv_store,
        &state.net_service,
        &mut state.wake_heap,
        &mut state.next_wake_seq,
    );
    batch.push(upd);
}

fn reload_all_instances(state: &mut WorkerState, batch: &mut Vec<WidgetInstanceUpdate>) {
    let ids: Vec<u64> = state.instances.keys().copied().collect();
    for id in ids {
        reload_single_instance(state, id, batch);
    }
}

fn reload_single_instance(
    state: &mut WorkerState,
    instance_id: u64,
    batch: &mut Vec<WidgetInstanceUpdate>,
) {
    let Some(slot) = state.instances.get_mut(&instance_id) else {
        return;
    };
    slot.generation = slot.generation.wrapping_add(1);
    slot.logs.push_info(
        "reload",
        format!("recompiled `{}` (gen {})", slot.spec.widget_id, slot.generation),
    );
    compile_slot(slot, state.dev_mode);
    let upd = evaluate_slot(
        instance_id,
        slot,
        state.dev_mode,
        None,
        None,
        &state.telemetry,
        &state.kv_store,
        &state.net_service,
        &mut state.wake_heap,
        &mut state.next_wake_seq,
    );
    batch.push(upd);
}

fn drain_due_wakes(state: &mut WorkerState, batch: &mut Vec<WidgetInstanceUpdate>) {
    let now = Instant::now();
    while let Some(Reverse(top)) = state.wake_heap.peek() {
        if top.deadline > now {
            break;
        }
        let item = state.wake_heap.pop().unwrap().0;
        let Some(slot) = state.instances.get_mut(&item.instance_id) else {
            continue;
        };
        if slot.wake_seq != item.seq {
            continue;
        }
        let upd = evaluate_slot(
            item.instance_id,
            slot,
            state.dev_mode,
            None,
            None,
            &state.telemetry,
            &state.kv_store,
            &state.net_service,
            &mut state.wake_heap,
            &mut state.next_wake_seq,
        );
        batch.push(upd);
    }
}

fn compile_slot(slot: &mut InstanceSlot, dev_mode: bool) {
    let source_text = fs::read_to_string(&slot.spec.script_path)
        .ok()
        .or_else(|| find_builtin_source(&slot.spec.widget_id).map(str::to_string));

    let Some(src) = source_text else {
        slot.compiled = None;
        slot.compile_errors = vec![WidgetCompileError {
            file: slot.spec.script_path.display().to_string(),
            line: 1,
            col: 1,
            message: format!("widget script not found: `{}`", slot.spec.widget_id),
            snippet_lines: Vec::new(),
        }];
        return;
    };

    let name = slot
        .spec
        .script_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&slot.spec.widget_id)
        .to_string();
    match compile_widget_source(&name, &slot.spec.widget_id, &src, dev_mode, Some(&slot.logs)) {
        Ok(compiled) => {
            slot.compiled = Some(compiled);
            slot.compile_errors.clear();
        }
        Err(errs) => {
            slot.compiled = None;
            slot.compile_errors = errs;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_slot(
    instance_id: u64,
    slot: &mut InstanceSlot,
    dev_mode: bool,
    action_slot: Option<&str>,
    stress_once: Option<WidgetStressKind>,
    telemetry: &Arc<HostTelemetrySnapshot>,
    kv_store: &Arc<WidgetKvStore>,
    net_service: &Arc<SwrNetService>,
    wake_heap: &mut BinaryHeap<Reverse<ScheduledWake>>,
    next_wake_seq: &mut u64,
) -> WidgetInstanceUpdate {
    let effective_size = slot.dev_override.size.unwrap_or(slot.spec.size);
    if let Some(compiled) = &slot.compiled {
        let eval = eval_widget_sandboxed(SandboxEvalRequest {
            compiled,
            instance_id,
            generation: slot.generation,
            size: effective_size,
            dev_mode,
            stress_once,
            telemetry: Arc::clone(telemetry),
            settings: Arc::clone(&slot.settings_arc),
            kv_store: Arc::clone(kv_store),
            net_service: Arc::clone(net_service),
            logs: slot.logs.clone(),
            action_slot,
        });
        slot.last_eval_at = Instant::now();

        let mut tree = eval.tree;
        if let Some(t) = tree.as_mut()
            && slot.dev_override.force_skeleton
        {
            t.skeleton_loading = true;
        }

        let health = if let Some(trap) = &eval.trap {
            WidgetHealthState::RuntimeTrap(trap.clone())
        } else {
            WidgetHealthState::Ok {
                render_us: eval.render_us,
            }
        };
        slot.last_health = health.clone();

        if let Some(ref t) = tree {
            slot.last_refresh_secs = t.next_refresh_secs.max(1);
            *next_wake_seq = next_wake_seq.wrapping_add(1);
            let seq = *next_wake_seq;
            slot.wake_seq = seq;
            wake_heap.push(Reverse(ScheduledWake {
                deadline: Instant::now() + Duration::from_secs(t.next_refresh_secs.max(1)),
                instance_id,
                seq,
            }));
        }

        let dev_snapshot = dev_mode.then(|| WidgetDevSnapshot {
            instance_id,
            widget_id: slot.spec.widget_id.clone(),
            script_path: slot.spec.script_path.display().to_string(),
            generation: slot.generation,
            health: health.clone(),
            ui_issues: Vec::new(),
            logs: slot.logs.snapshot(),
            kv_bytes: kv_store.bytes_used(&compiled.manifest.id),
            active_override: slot.dev_override.clone(),
        });

        WidgetInstanceUpdate {
            instance_id,
            generation: slot.generation,
            size: effective_size,
            manifest: Some((*compiled.manifest).clone()),
            tree,
            health,
            actions: eval.actions,
            dev_snapshot,
        }
    } else {
        let health = WidgetHealthState::CompileError(slot.compile_errors.clone());
        slot.last_health = health.clone();
        let dev_snapshot = dev_mode.then(|| WidgetDevSnapshot {
            instance_id,
            widget_id: slot.spec.widget_id.clone(),
            script_path: slot.spec.script_path.display().to_string(),
            generation: slot.generation,
            health: health.clone(),
            ui_issues: Vec::new(),
            logs: slot.logs.snapshot(),
            kv_bytes: 0,
            active_override: slot.dev_override.clone(),
        });
        WidgetInstanceUpdate {
            instance_id,
            generation: slot.generation,
            size: effective_size,
            manifest: None,
            tree: None,
            health,
            actions: Vec::new(),
            dev_snapshot,
        }
    }
}
