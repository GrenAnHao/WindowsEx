use std::cmp::Reverse;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use shell_widget_ir::{
    CallbackToken, WidgetCompileError, WidgetDevOverride, WidgetDevSnapshot, WidgetHealthState,
    WidgetManifest, WidgetSize, WidgetStressKind, WidgetTree,
};

use crate::builtins::find_builtin_source;
use crate::compiler::{CompiledWidget, compile_widget_source};
use crate::host::{HostAction, HostLogBuffer, HostTelemetrySnapshot, SwrNetService, WidgetKvStore};
use crate::sandbox::{SandboxEvalRequest, eval_widget_sandboxed};

const HOT_RELOAD_DEBOUNCE: Duration = Duration::from_millis(100);
const MAX_COMPILED_CACHE_ENTRIES: usize = 64;

type CompiledCacheKey = (String, PathBuf, u64, bool);
type CompiledCache = HashMap<CompiledCacheKey, Arc<CompiledWidget>>;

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
    ReloadPaths(Vec<PathBuf>),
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
    /// Updates the set of currently visible/active instance IDs so hidden background pages and
    /// closed Notification Center slots hibernate at 0 Hz until revealed.
    SetActiveInstances(HashSet<u64>),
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
    compiled: Option<Arc<CompiledWidget>>,
    compile_errors: Vec<WidgetCompileError>,
    dirty_reload: bool,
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
            .stack_size(8 * 1024 * 1024)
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
    if let Err(err) = fs::create_dir_all(scripts_dir) {
        eprintln!(
            "[shell-widgets] failed to create scripts dir `{}`: {err}",
            scripts_dir.display()
        );
    }
    let pending_tx = tx;
    let mut watcher = match notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
        if let Ok(event) = res
            && matches!(
                event.kind,
                EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
            )
        {
            let rn_paths: Vec<PathBuf> = event
                .paths
                .into_iter()
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("rn")))
                .collect();
            if !rn_paths.is_empty() {
                let _ = pending_tx.send(WidgetCommand::ReloadPaths(rn_paths));
            }
        }
    }) {
        Ok(w) => w,
        Err(err) => {
            eprintln!(
                "[shell-widgets] failed to initialize notify watcher for `{}`: {err}",
                scripts_dir.display()
            );
            return None;
        }
    };
    if let Err(err) = watcher.watch(scripts_dir, RecursiveMode::NonRecursive) {
        eprintln!(
            "[shell-widgets] failed to watch scripts dir `{}`: {err}",
            scripts_dir.display()
        );
        return None;
    }
    Some(watcher)
}

struct WorkerState {
    dev_mode: bool,
    telemetry: Arc<HostTelemetrySnapshot>,
    kv_store: Arc<WidgetKvStore>,
    net_service: Arc<SwrNetService>,
    compiled_cache: CompiledCache,
    instances: HashMap<u64, InstanceSlot>,
    active_instances: Option<HashSet<u64>>,
    wake_heap: BinaryHeap<Reverse<ScheduledWake>>,
    next_wake_seq: u64,
    last_reload_at: Option<Instant>,
    pending_reload_all: bool,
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
        compiled_cache: HashMap::new(),
        instances: HashMap::new(),
        active_instances: None,
        wake_heap: BinaryHeap::new(),
        next_wake_seq: 1,
        last_reload_at: None,
        pending_reload_all: false,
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
            let reload_all = std::mem::take(&mut state.pending_reload_all);
            let changed_paths: Vec<PathBuf> = state.pending_reload_paths.drain().collect();
            if reload_all {
                state.compiled_cache.clear();
                reload_matching_instances(&mut state, None, &mut batch);
            } else if !changed_paths.is_empty() {
                invalidate_cache_for_paths(&mut state.compiled_cache, &changed_paths);
                reload_matching_instances(&mut state, Some(&changed_paths), &mut batch);
            }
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
    earliest
}

fn process_command(
    state: &mut WorkerState,
    cmd: WidgetCommand,
    batch: &mut Vec<WidgetInstanceUpdate>,
) -> bool {
    match cmd {
        WidgetCommand::Shutdown => return true,
        WidgetCommand::Mount(spec) => mount_instance(state, spec, batch),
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
        WidgetCommand::InvokeCallback(token) => handle_callback(state, &token, batch),
        WidgetCommand::UpdateTelemetry(tel) => handle_update_telemetry_tick(state, tel, batch),
        WidgetCommand::ForceReloadAll => {
            state.pending_reload_all = true;
            state.last_reload_at = Some(Instant::now());
        }
        WidgetCommand::ReloadPaths(paths) => {
            state.pending_reload_paths.extend(paths);
            state.last_reload_at = Some(Instant::now());
        }
        WidgetCommand::ForceReloadInstance(id) => reload_single_instance(state, id, true, batch),
        WidgetCommand::SingleStepTick(id) => eval_and_push_slot(state, id, None, None, batch),
        WidgetCommand::ClearKv(widget_id) => handle_clear_kv(state, &widget_id, batch),
        WidgetCommand::SetDevMode(enabled) => {
            if state.dev_mode != enabled {
                state.dev_mode = enabled;
                state.compiled_cache.clear();
                for slot in state.instances.values_mut() {
                    slot.logs.set_enabled(enabled);
                }
                reload_matching_instances(state, None, batch);
            }
        }
        WidgetCommand::ApplyOverride {
            instance_id,
            override_cfg,
        } => {
            if let Some(slot) = state.instances.get_mut(&instance_id) {
                slot.dev_override = override_cfg;
                eval_and_push_slot(state, instance_id, None, None, batch);
            }
        }
        WidgetCommand::InjectStress { instance_id, kind } => {
            eval_and_push_slot(state, instance_id, None, Some(kind), batch);
        }
        WidgetCommand::SetActiveInstances(next_active) => {
            let newly_activated: Vec<u64> = match &state.active_instances {
                Some(prev) => next_active
                    .iter()
                    .copied()
                    .filter(|id| !prev.contains(id) && state.instances.contains_key(id))
                    .collect(),
                None => Vec::new(),
            };
            state.active_instances = Some(next_active);
            for id in newly_activated {
                eval_and_push_slot(state, id, None, None, batch);
            }
        }
    }
    false
}

fn handle_clear_kv(
    state: &mut WorkerState,
    widget_id: &str,
    batch: &mut Vec<WidgetInstanceUpdate>,
) {
    state.kv_store.clear_widget(widget_id);
    let ids: Vec<u64> = state
        .instances
        .iter()
        .filter(|(_, s)| s.spec.widget_id == widget_id)
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        state
            .kv_store
            .clear_widget(&crate::host::instance_kv_namespace(widget_id, id));
        if let Some(slot) = state.instances.get_mut(&id) {
            slot.logs
                .push_info("dev", format!("KV cleared for `{widget_id}`"));
        }
        eval_and_push_slot(state, id, None, None, batch);
    }
}

fn eval_and_push_slot(
    state: &mut WorkerState,
    instance_id: u64,
    action_slot: Option<&str>,
    stress_once: Option<WidgetStressKind>,
    batch: &mut Vec<WidgetInstanceUpdate>,
) {
    let Some(slot) = state.instances.get_mut(&instance_id) else {
        return;
    };
    if slot.dirty_reload {
        slot.dirty_reload = false;
        slot.generation = slot.generation.wrapping_add(1);
        slot.logs.push_info(
            "reload",
            format!("recompiled `{}` (gen {})", slot.spec.widget_id, slot.generation),
        );
        compile_slot(slot, state.dev_mode, &mut state.compiled_cache);
    }
    let upd = evaluate_slot(
        instance_id,
        slot,
        state.dev_mode,
        action_slot,
        stress_once,
        &state.telemetry,
        &state.kv_store,
        &state.net_service,
        &mut state.wake_heap,
        &mut state.next_wake_seq,
    );
    batch.push(upd);
}

#[inline]
fn is_instance_active(active: &Option<HashSet<u64>>, id: u64) -> bool {
    active.as_ref().is_none_or(|set| set.contains(&id))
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
    eval_and_push_slot(state, instance_id, None, None, batch);
}

fn handle_update_telemetry_tick(
    state: &mut WorkerState,
    tel: Arc<HostTelemetrySnapshot>,
    batch: &mut Vec<WidgetInstanceUpdate>,
) {
    let prev = &state.telemetry;
    let locale_or_appearance_changed = prev.locale != tel.locale
        || prev.dark_mode != tel.dark_mode
        || prev.reduce_transparency != tel.reduce_transparency;
    let media_changed = prev.media_active != tel.media_active
        || prev.media_title != tel.media_title
        || prev.media_artist != tel.media_artist
        || prev.media_album != tel.media_album
        || prev.media_app_name != tel.media_app_name
        || prev.media_playing != tel.media_playing
        || prev.media_has_artwork != tel.media_has_artwork
        || prev.media_bg_top != tel.media_bg_top
        || prev.media_bg_bottom != tel.media_bg_bottom
        || prev.media_position_secs != tel.media_position_secs
        || prev.media_duration_secs != tel.media_duration_secs
        || (prev.media_progress_01 - tel.media_progress_01).abs() >= 0.005;
    let audio_changed = prev.audio_volume_percent != tel.audio_volume_percent
        || prev.audio_muted != tel.audio_muted;
    let clip_changed = prev.clipboard_seq != tel.clipboard_seq;
    state.telemetry = tel;
    let now = Instant::now();
    let ids_to_tick: Vec<u64> = state
        .instances
        .iter()
        .filter_map(|(&id, slot)| {
            if locale_or_appearance_changed {
                return Some(id);
            }
            if !is_instance_active(&state.active_instances, id) {
                return None;
            }
            let compiled = slot.compiled.as_ref()?;
            let perms = &compiled.manifest.permissions;
            let has_media = perms.iter().any(|p| p == "media.control");
            let has_audio = perms.iter().any(|p| p == "audio.control");
            let has_clip = perms.iter().any(|p| p == "clipboard.summary");
            if (media_changed && has_media)
                || (audio_changed && has_audio)
                || (clip_changed && has_clip)
            {
                return Some(id);
            }
            let wants_live_tel = has_media
                || has_audio
                || has_clip
                || perms.iter().any(|p| p == "sys.metrics")
                || (slot.last_refresh_secs <= 2 && perms.iter().any(|p| p == "time"));
            let cadence = Duration::from_secs(slot.last_refresh_secs.clamp(1, 5))
                .saturating_sub(Duration::from_millis(120));
            (wants_live_tel && now.duration_since(slot.last_eval_at) >= cadence).then_some(id)
        })
        .collect();
    for id in ids_to_tick {
        eval_and_push_slot(state, id, None, None, batch);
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
        dirty_reload: false,
        logs,
        dev_override: WidgetDevOverride::default(),
        last_health: WidgetHealthState::Ok { render_us: 0 },
        last_eval_at: Instant::now() - Duration::from_secs(60),
        last_refresh_secs: 60,
    };
    compile_slot(&mut slot, state.dev_mode, &mut state.compiled_cache);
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
    eval_and_push_slot(state, token.instance_id, Some(token.slot_id.as_str()), None, batch);
}

fn paths_match(slot_path: &Path, changed: &Path) -> bool {
    slot_path == changed
        || slot_path
            .file_name()
            .zip(changed.file_name())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}

fn invalidate_cache_for_paths(cache: &mut CompiledCache, changed_paths: &[PathBuf]) {
    cache.retain(|(_, cached_path, _, _), _| {
        !changed_paths.iter().any(|p| paths_match(cached_path, p))
    });
}

fn reload_matching_instances(
    state: &mut WorkerState,
    changed_paths: Option<&[PathBuf]>,
    batch: &mut Vec<WidgetInstanceUpdate>,
) {
    let ids: Vec<u64> = state
        .instances
        .iter()
        .filter_map(|(&id, slot)| {
            let matches = changed_paths.is_none_or(|paths| {
                paths
                    .iter()
                    .any(|p| paths_match(&slot.spec.script_path, p))
            });
            matches.then_some(id)
        })
        .collect();
    for id in ids {
        reload_single_instance(state, id, false, batch);
    }
}

fn reload_single_instance(
    state: &mut WorkerState,
    instance_id: u64,
    force_even_if_inactive: bool,
    batch: &mut Vec<WidgetInstanceUpdate>,
) {
    let is_active = is_instance_active(&state.active_instances, instance_id);
    let Some(slot) = state.instances.get_mut(&instance_id) else {
        return;
    };
    if force_even_if_inactive {
        let slot_path = slot.spec.script_path.clone();
        invalidate_cache_for_paths(&mut state.compiled_cache, &[slot_path]);
    }
    slot.dirty_reload = true;
    if is_active || force_even_if_inactive {
        eval_and_push_slot(state, instance_id, None, None, batch);
    }
}

fn drain_due_wakes(state: &mut WorkerState, batch: &mut Vec<WidgetInstanceUpdate>) {
    let now = Instant::now();
    while let Some(Reverse(top)) = state.wake_heap.peek() {
        if top.deadline > now {
            break;
        }
        let item = state.wake_heap.pop().unwrap().0;
        let Some(slot) = state.instances.get(&item.instance_id) else {
            continue;
        };
        if slot.wake_seq != item.seq {
            continue;
        }
        if !is_instance_active(&state.active_instances, item.instance_id) {
            continue;
        }
        eval_and_push_slot(state, item.instance_id, None, None, batch);
    }
}

fn hash_source_text(src: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    src.hash(&mut hasher);
    hasher.finish()
}

fn compile_slot(slot: &mut InstanceSlot, dev_mode: bool, cache: &mut CompiledCache) {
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

    let cache_key = (
        slot.spec.widget_id.clone(),
        slot.spec.script_path.clone(),
        hash_source_text(&src),
        dev_mode,
    );
    if let Some(cached) = cache.get(&cache_key) {
        slot.compiled = Some(Arc::clone(cached));
        slot.compile_errors.clear();
        return;
    }

    let name = slot
        .spec
        .script_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&slot.spec.widget_id)
        .to_string();
    match compile_widget_source(&name, &slot.spec.widget_id, &src, dev_mode, Some(&slot.logs)) {
        Ok(compiled) => {
            let shared = Arc::new(compiled);
            if cache.len() >= MAX_COMPILED_CACHE_ENTRIES {
                cache.clear();
            }
            cache.insert(cache_key, Arc::clone(&shared));
            slot.compiled = Some(shared);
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

        let refresh_secs = if let Some(ref t) = tree {
            let secs = t.next_refresh_secs.max(1);
            slot.last_refresh_secs = secs;
            Some(secs)
        } else if eval.trap.is_some() {
            Some(slot.last_refresh_secs.clamp(15, 300))
        } else {
            None
        };
        if let Some(secs) = refresh_secs {
            *next_wake_seq = next_wake_seq.wrapping_add(1);
            let seq = *next_wake_seq;
            slot.wake_seq = seq;
            wake_heap.push(Reverse(ScheduledWake {
                deadline: Instant::now() + Duration::from_secs(secs),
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
            kv_bytes: kv_store.bytes_used(&crate::host::instance_kv_namespace(
                &compiled.manifest.id,
                instance_id,
            )),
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
