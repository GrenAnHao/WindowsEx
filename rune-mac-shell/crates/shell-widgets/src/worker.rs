use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet};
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
use crate::host::context::read_bits;
use crate::host::{HostAction, HostLogBuffer, HostTelemetrySnapshot, SwrNetService, WidgetKvStore, instance_kv_namespace};
use crate::sandbox::{SandboxEvalRequest, eval_widget_sandboxed};

const HOT_RELOAD_DEBOUNCE: Duration = Duration::from_millis(100);
const MAX_COMPILED_CACHE_ENTRIES: usize = 64;

type CompiledCache = HashMap<(String, PathBuf, u64, bool), Arc<CompiledWidget>>;

#[derive(Clone, Debug)]
pub struct WidgetMountSpec {
    pub instance_id: u64, pub widget_id: String, pub script_path: PathBuf,
    pub size: WidgetSize, pub settings: BTreeMap<String, String>,
}

pub enum WidgetCommand {
    Mount(WidgetMountSpec),
    Unmount(u64),
    PurgeInstance(u64),
    Resize { instance_id: u64, size: WidgetSize },
    UpdateSettings { instance_id: u64, settings: BTreeMap<String, String> },
    InvokeCallback(CallbackToken),
    UpdateTelemetry(Arc<HostTelemetrySnapshot>),
    ForceReloadAll,
    ReloadPaths(Vec<PathBuf>),
    ForceReloadInstance(u64),
    SingleStepTick(u64),
    ClearKv(String),
    SetDevMode(bool),
    ApplyOverride { instance_id: u64, override_cfg: WidgetDevOverride },
    InjectStress { instance_id: u64, kind: WidgetStressKind },
    SetActiveInstances(HashSet<u64>),
    Shutdown,
}

#[derive(Clone, Debug)]
pub struct WidgetInstanceUpdate {
    pub instance_id: u64, pub generation: u64, pub size: WidgetSize, pub manifest: Option<WidgetManifest>,
    pub tree: Option<Arc<WidgetTree>>, pub health: WidgetHealthState, pub actions: Vec<HostAction>,
    pub dev_snapshot: Option<WidgetDevSnapshot>,
}

struct InstanceSlot {
    spec: WidgetMountSpec, settings_arc: Arc<BTreeMap<String, String>>, generation: u64,
    compiled: Option<Arc<CompiledWidget>>, compile_errors: Vec<WidgetCompileError>, dirty_reload: bool,
    logs: HostLogBuffer, dev_override: WidgetDevOverride,
    last_eval_at: Instant, last_refresh_secs: u64, last_read_mask: u16, background_deadline: Option<(Instant, i64)>,
}

pub struct WidgetRuntimeHandle {
    tx: mpsc::Sender<WidgetCommand>, net_service: Arc<SwrNetService>,
    _watcher: Option<RecommendedWatcher>, join_handle: Mutex<Option<JoinHandle<()>>>,
}

impl WidgetRuntimeHandle {
    pub fn start(scripts_dir: PathBuf, kv_dir: PathBuf, dev_mode: bool, on_update: Arc<dyn Fn(Vec<WidgetInstanceUpdate>) + Send + Sync>) -> Self {
        let (tx, rx) = mpsc::channel::<WidgetCommand>();
        let tx_net = tx.clone();
        let net_service = Arc::new(SwrNetService::start(Arc::new(move |id| { let _ = tx_net.send(WidgetCommand::SingleStepTick(id)); })));
        let watcher = start_scripts_watcher(&scripts_dir, tx.clone());
        let (net_w, kv_store) = (Arc::clone(&net_service), Arc::new(WidgetKvStore::with_dir(kv_dir)));
        let join_handle = thread::Builder::new().name("widget-worker".into()).stack_size(8 * 1024 * 1024)
            .spawn(move || run_worker_loop(rx, net_w, kv_store, dev_mode, on_update)).ok();
        Self { tx, net_service, _watcher: watcher, join_handle: Mutex::new(join_handle) }
    }
    pub fn send(&self, cmd: WidgetCommand) { let _ = self.tx.send(cmd); }
    pub fn net_service(&self) -> &Arc<SwrNetService> { &self.net_service }
    pub fn shutdown(&self) {
        let _ = self.tx.send(WidgetCommand::Shutdown);
        self.net_service.shutdown();
        if let Ok(mut g) = self.join_handle.lock() && let Some(jh) = g.take() { let _ = jh.join(); }
    }
}

impl Drop for WidgetRuntimeHandle { fn drop(&mut self) { self.shutdown(); } }

fn start_scripts_watcher(scripts_dir: &Path, tx: mpsc::Sender<WidgetCommand>) -> Option<RecommendedWatcher> {
    let _ = fs::create_dir_all(scripts_dir);
    let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
        if let Ok(ev) = res && matches!(ev.kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)) {
            let rn: Vec<_> = ev.paths.into_iter().filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("rn"))).collect();
            if !rn.is_empty() { let _ = tx.send(WidgetCommand::ReloadPaths(rn)); }
        }
    }).ok()?;
    watcher.watch(scripts_dir, RecursiveMode::NonRecursive).ok()?;
    Some(watcher)
}

struct WorkerState {
    dev_mode: bool, telemetry: Arc<HostTelemetrySnapshot>, kv_store: Arc<WidgetKvStore>, net_service: Arc<SwrNetService>,
    compiled_cache: CompiledCache, instances: HashMap<u64, InstanceSlot>, active_instances: Option<HashSet<u64>>,
    next_wakes: HashMap<u64, Instant>, last_reload_at: Option<Instant>, pending_reload_all: bool,
    pending_reload_paths: HashSet<PathBuf>, on_update: Arc<dyn Fn(Vec<WidgetInstanceUpdate>) + Send + Sync>,
}

fn run_worker_loop(
    rx: mpsc::Receiver<WidgetCommand>, net_service: Arc<SwrNetService>, kv_store: Arc<WidgetKvStore>,
    dev_mode: bool, on_update: Arc<dyn Fn(Vec<WidgetInstanceUpdate>) + Send + Sync>,
) {
    let mut state = WorkerState {
        dev_mode, telemetry: Arc::new(HostTelemetrySnapshot::default()), kv_store, net_service,
        compiled_cache: HashMap::new(), instances: HashMap::new(), active_instances: None,
        next_wakes: HashMap::new(), last_reload_at: None, pending_reload_all: false, pending_reload_paths: HashSet::new(), on_update,
    };
    loop {
        let first_cmd = match next_sleep_duration(&state) {
            Some(dur) => match rx.recv_timeout(dur) { Ok(c) => Some(c), Err(mpsc::RecvTimeoutError::Timeout) => None, Err(mpsc::RecvTimeoutError::Disconnected) => break },
            None => match rx.recv() { Ok(c) => Some(c), Err(_) => break },
        };
        let mut batch = Vec::new();
        let mut should_stop = first_cmd.is_some_and(|c| process_command(&mut state, c, &mut batch));
        while !should_stop {
            let Ok(cmd) = rx.try_recv() else { break; };
            should_stop |= process_command(&mut state, cmd, &mut batch);
        }
        if let Some(ts) = state.last_reload_at && ts.elapsed() >= HOT_RELOAD_DEBOUNCE {
            state.last_reload_at = None;
            let paths: Vec<_> = state.pending_reload_paths.drain().collect();
            if std::mem::take(&mut state.pending_reload_all) {
                state.compiled_cache.clear();
                reload_matching(&mut state, None, &mut batch);
            } else if !paths.is_empty() {
                invalidate_cache_for_paths(&mut state.compiled_cache, &paths);
                reload_matching(&mut state, Some(&paths), &mut batch);
            }
        }
        drain_due_wakes(&mut state, &mut batch);
        state.kv_store.flush_if_due(should_stop);
        if !batch.is_empty() { (state.on_update)(batch); }
        if should_stop { break; }
    }
    state.kv_store.flush_if_due(true);
}

fn next_sleep_duration(state: &WorkerState) -> Option<Duration> {
    let now = Instant::now();
    let mut earliest = state.next_wakes.values().min().map(|dl| dl.saturating_duration_since(now));
    if let Some(ts) = state.last_reload_at {
        let rem = HOT_RELOAD_DEBOUNCE.saturating_sub(ts.elapsed());
        earliest = Some(earliest.map_or(rem, |d| d.min(rem)));
    }
    if let Some(delay) = state.kv_store.pending_flush_delay() {
        earliest = Some(earliest.map_or(delay, |d| d.min(delay)));
    }
    earliest
}

fn process_command(state: &mut WorkerState, cmd: WidgetCommand, batch: &mut Vec<WidgetInstanceUpdate>) -> bool {
    match cmd {
        WidgetCommand::Shutdown => return true,
        WidgetCommand::Mount(spec) => {
            let (id, settings_arc) = (spec.instance_id, Arc::new(spec.settings.clone()));
            let mut slot = InstanceSlot {
                spec, settings_arc, generation: 1, compiled: None, compile_errors: Vec::new(), dirty_reload: false,
                logs: HostLogBuffer::new(state.dev_mode), dev_override: WidgetDevOverride::default(),
                last_eval_at: Instant::now() - Duration::from_secs(60), last_refresh_secs: 60, last_read_mask: 0, background_deadline: None,
            };
            compile_slot(&mut slot, state.dev_mode, &mut state.compiled_cache);
            let upd = evaluate_slot(id, &mut slot, state.dev_mode, None, None, &state.telemetry, &state.kv_store, &state.net_service, &mut state.next_wakes);
            state.instances.insert(id, slot);
            batch.push(upd);
        }
        WidgetCommand::Unmount(id) => { state.instances.remove(&id); state.next_wakes.remove(&id); }
        WidgetCommand::PurgeInstance(id) => { state.instances.remove(&id); state.next_wakes.remove(&id); state.kv_store.purge_instance(id); }
        WidgetCommand::Resize { instance_id, size } => {
            if let Some(s) = state.instances.get_mut(&instance_id) { s.spec.size = size; eval_and_push_slot(state, instance_id, None, None, batch); }
        }
        WidgetCommand::UpdateSettings { instance_id, settings } => {
            if let Some(s) = state.instances.get_mut(&instance_id) { s.spec.settings = settings.clone(); s.settings_arc = Arc::new(settings); eval_and_push_slot(state, instance_id, None, None, batch); }
        }
        WidgetCommand::InvokeCallback(token) => {
            if let Some(slot) = state.instances.get_mut(&token.instance_id) {
                if slot.generation != token.generation {
                    slot.logs.push_warn("callback", format!("dropped stale CallbackToken `{}` (gen {} != {})", token.slot_id, token.generation, slot.generation));
                } else {
                    slot.logs.push_info("callback", format!("on_action(`{}`)", token.slot_id));
                    eval_and_push_slot(state, token.instance_id, Some(token.slot_id.as_str()), None, batch);
                }
            }
        }
        WidgetCommand::UpdateTelemetry(tel) => handle_update_telemetry_tick(state, tel, batch),
        WidgetCommand::ForceReloadAll => { state.pending_reload_all = true; state.last_reload_at = Some(Instant::now()); }
        WidgetCommand::ReloadPaths(paths) => { state.pending_reload_paths.extend(paths); state.last_reload_at = Some(Instant::now()); }
        WidgetCommand::ForceReloadInstance(id) => reload_single_instance(state, id, true, batch),
        WidgetCommand::SingleStepTick(id) => eval_and_push_slot(state, id, None, None, batch),
        WidgetCommand::ClearKv(wid) => {
            state.kv_store.clear_widget(&wid);
            let ids: Vec<_> = state.instances.iter().filter(|(_, s)| s.spec.widget_id == wid).map(|(&id, _)| id).collect();
            for id in ids {
                state.kv_store.clear_widget(&instance_kv_namespace(&wid, id));
                if let Some(s) = state.instances.get_mut(&id) { s.logs.push_info("dev", format!("KV cleared for `{wid}`")); }
                eval_and_push_slot(state, id, None, None, batch);
            }
        }
        WidgetCommand::SetDevMode(enabled) => if state.dev_mode != enabled {
            state.dev_mode = enabled; state.compiled_cache.clear();
            for s in state.instances.values_mut() { s.logs.set_enabled(enabled); }
            reload_matching(state, None, batch);
        },
        WidgetCommand::ApplyOverride { instance_id, override_cfg } => {
            if let Some(s) = state.instances.get_mut(&instance_id) { s.dev_override = override_cfg; eval_and_push_slot(state, instance_id, None, None, batch); }
        }
        WidgetCommand::InjectStress { instance_id, kind } => eval_and_push_slot(state, instance_id, None, Some(kind), batch),
        WidgetCommand::SetActiveInstances(next_active) => {
            let newly_active: Vec<_> = state.active_instances.as_ref().map_or(Vec::new(), |prev| {
                next_active.iter().copied().filter(|id| !prev.contains(id) && state.instances.contains_key(id)).collect()
            });
            state.active_instances = Some(next_active);
            for id in newly_active { eval_and_push_slot(state, id, None, None, batch); }
        }
    }
    false
}

fn eval_and_push_slot(state: &mut WorkerState, instance_id: u64, action_slot: Option<&str>, stress_once: Option<WidgetStressKind>, batch: &mut Vec<WidgetInstanceUpdate>) {
    let Some(slot) = state.instances.get_mut(&instance_id) else { return; };
    if slot.dirty_reload {
        slot.dirty_reload = false; slot.generation = slot.generation.wrapping_add(1);
        slot.logs.push_info("reload", format!("recompiled `{}` (gen {})", slot.spec.widget_id, slot.generation));
        compile_slot(slot, state.dev_mode, &mut state.compiled_cache);
    }
    batch.push(evaluate_slot(instance_id, slot, state.dev_mode, action_slot, stress_once, &state.telemetry, &state.kv_store, &state.net_service, &mut state.next_wakes));
}

#[inline]
fn is_instance_active(active: &Option<HashSet<u64>>, id: u64) -> bool { active.as_ref().is_none_or(|set| set.contains(&id)) }

fn diff_telemetry_bits(a: &HostTelemetrySnapshot, b: &HostTelemetrySnapshot) -> (bool, u16) {
    let global = a.locale != b.locale || a.dark_mode != b.dark_mode || a.reduce_transparency != b.reduce_transparency || a.location_name != b.location_name;
    let mut bits = 0u16;
    if (a.unix_secs, a.second, a.minute, a.hour, a.day, a.month, a.year, a.local_utc_offset_secs)
        != (b.unix_secs, b.second, b.minute, b.hour, b.day, b.month, b.year, b.local_utc_offset_secs) { bits |= read_bits::TIME; }
    if (a.cpu_percent, a.ram_percent, a.disk_c_percent, a.net_down_kbps, a.net_up_kbps)
        != (b.cpu_percent, b.ram_percent, b.disk_c_percent, b.net_down_kbps, b.net_up_kbps) { bits |= read_bits::SYS_METRICS; }
    if a.batteries != b.batteries { bits |= read_bits::BATTERIES; }
    if (a.media_active, &a.media_title, &a.media_artist, &a.media_album, &a.media_app_name, a.media_playing, a.media_has_artwork, a.media_bg_top, a.media_bg_bottom, a.media_position_secs, a.media_duration_secs)
        != (b.media_active, &b.media_title, &b.media_artist, &b.media_album, &b.media_app_name, b.media_playing, b.media_has_artwork, b.media_bg_top, b.media_bg_bottom, b.media_position_secs, b.media_duration_secs)
        || (a.media_progress_01 - b.media_progress_01).abs() >= 0.005 { bits |= read_bits::MEDIA; }
    if (a.audio_volume_percent, a.audio_muted) != (b.audio_volume_percent, b.audio_muted) { bits |= read_bits::AUDIO; }
    if (a.clipboard_seq, &a.clipboard_preview) != (b.clipboard_seq, &b.clipboard_preview) { bits |= read_bits::CLIPBOARD; }
    (global, bits)
}

fn handle_update_telemetry_tick(state: &mut WorkerState, tel: Arc<HostTelemetrySnapshot>, batch: &mut Vec<WidgetInstanceUpdate>) {
    let ((global_changed, changed_bits), unix_now, now) = (diff_telemetry_bits(&state.telemetry, &tel), tel.unix_secs, Instant::now());
    state.telemetry = tel;
    let (instant_bits, poll_bits) = (read_bits::MEDIA | read_bits::AUDIO | read_bits::CLIPBOARD, read_bits::TIME | read_bits::SYS_METRICS | read_bits::BATTERIES);
    let ids: Vec<u64> = state.instances.iter().filter_map(|(&id, slot)| {
        if global_changed { return Some(id); }
        if !is_instance_active(&state.active_instances, id) {
            return slot.background_deadline.is_some_and(|(dl, end)| now >= dl || unix_now >= end).then_some(id);
        }
        let ov = slot.last_read_mask & changed_bits;
        ((ov & instant_bits) != 0 || ((ov & poll_bits) != 0 && now.duration_since(slot.last_eval_at) >= Duration::from_secs(slot.last_refresh_secs.max(1)).saturating_sub(Duration::from_millis(120)))).then_some(id)
    }).collect();
    for id in ids { eval_and_push_slot(state, id, None, None, batch); }
}

fn paths_match(slot_path: &Path, changed: &Path) -> bool {
    slot_path == changed || slot_path.file_name().zip(changed.file_name()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}
fn invalidate_cache_for_paths(cache: &mut CompiledCache, changed: &[PathBuf]) {
    cache.retain(|(_, p, _, _), _| !changed.iter().any(|cp| paths_match(p, cp)));
}
fn reload_matching(state: &mut WorkerState, changed: Option<&[PathBuf]>, batch: &mut Vec<WidgetInstanceUpdate>) {
    let ids: Vec<_> = state.instances.iter().filter_map(|(&id, s)| changed.is_none_or(|ps| ps.iter().any(|p| paths_match(&s.spec.script_path, p))).then_some(id)).collect();
    for id in ids { reload_single_instance(state, id, false, batch); }
}
fn reload_single_instance(state: &mut WorkerState, id: u64, force: bool, batch: &mut Vec<WidgetInstanceUpdate>) {
    let active = is_instance_active(&state.active_instances, id);
    let Some(slot) = state.instances.get_mut(&id) else { return; };
    if force { let p = slot.spec.script_path.clone(); invalidate_cache_for_paths(&mut state.compiled_cache, &[p]); }
    slot.dirty_reload = true;
    if active || force { eval_and_push_slot(state, id, None, None, batch); }
}

fn drain_due_wakes(state: &mut WorkerState, batch: &mut Vec<WidgetInstanceUpdate>) {
    let now = Instant::now();
    let due: Vec<_> = state.next_wakes.iter().filter_map(|(&id, &dl)| (dl <= now).then_some(id)).collect();
    for id in due {
        state.next_wakes.remove(&id);
        if is_instance_active(&state.active_instances, id) || state.instances.get(&id).and_then(|s| s.background_deadline).is_some_and(|(dl, _)| dl <= now) {
            eval_and_push_slot(state, id, None, None, batch);
        }
    }
}

fn compile_slot(slot: &mut InstanceSlot, dev_mode: bool, cache: &mut CompiledCache) {
    let Some(src) = fs::read_to_string(&slot.spec.script_path).ok().or_else(|| find_builtin_source(&slot.spec.widget_id).map(str::to_string)) else {
        slot.compiled = None;
        slot.compile_errors = vec![WidgetCompileError {
            file: slot.spec.script_path.display().to_string(), line: 1, col: 1,
            message: format!("widget script not found: `{}`", slot.spec.widget_id), snippet_lines: Vec::new(),
        }];
        return;
    };
    let mut h = DefaultHasher::new(); src.hash(&mut h);
    let key = (slot.spec.widget_id.clone(), slot.spec.script_path.clone(), h.finish(), dev_mode);
    if let Some(cached) = cache.get(&key) { slot.compiled = Some(Arc::clone(cached)); slot.compile_errors.clear(); return; }
    let name = slot.spec.script_path.file_name().and_then(|s| s.to_str()).unwrap_or(&slot.spec.widget_id).to_string();
    match compile_widget_source(&name, &slot.spec.widget_id, &src, dev_mode, Some(&slot.logs)) {
        Ok(compiled) => {
            let shared = Arc::new(compiled);
            if cache.len() >= MAX_COMPILED_CACHE_ENTRIES { cache.clear(); }
            cache.insert(key, Arc::clone(&shared));
            slot.compiled = Some(shared); slot.compile_errors.clear();
        }
        Err(errs) => { slot.compiled = None; slot.compile_errors = errs; }
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_slot(
    instance_id: u64, slot: &mut InstanceSlot, dev_mode: bool, action_slot: Option<&str>, stress_once: Option<WidgetStressKind>,
    telemetry: &Arc<HostTelemetrySnapshot>, kv_store: &Arc<WidgetKvStore>, net_service: &Arc<SwrNetService>, next_wakes: &mut HashMap<u64, Instant>,
) -> WidgetInstanceUpdate {
    let effective_size = slot.dev_override.size.unwrap_or(slot.spec.size);
    let make_dev = |health: &WidgetHealthState, kv_bytes: usize| dev_mode.then(|| WidgetDevSnapshot {
        instance_id, widget_id: slot.spec.widget_id.clone(), script_path: slot.spec.script_path.display().to_string(),
        generation: slot.generation, health: health.clone(), ui_issues: Vec::new(), logs: slot.logs.snapshot(),
        kv_bytes, active_override: slot.dev_override.clone(),
    });
    if let Some(compiled) = &slot.compiled {
        let eval = eval_widget_sandboxed(SandboxEvalRequest {
            compiled, instance_id, generation: slot.generation, size: effective_size, dev_mode, stress_once,
            telemetry: Arc::clone(telemetry), settings: Arc::clone(&slot.settings_arc),
            kv_store: Arc::clone(kv_store), net_service: Arc::clone(net_service), logs: slot.logs.clone(), action_slot,
        });
        let now = Instant::now();
        (slot.last_eval_at, slot.last_read_mask) = (now, eval.read_mask);
        let mut tree = eval.tree;
        if let Some(t) = tree.as_mut() && slot.dev_override.force_skeleton { t.skeleton_loading = true; }
        let health = eval.trap.as_ref().map_or(WidgetHealthState::Ok { render_us: eval.render_us }, |t| WidgetHealthState::RuntimeTrap(t.clone()));
        let ns = instance_kv_namespace(&compiled.manifest.id, instance_id);
        slot.background_deadline = (kv_store.get_value(&ns, "running").as_deref() == Some("1"))
            .then(|| kv_store.get_value(&ns, "end_unix")?.parse::<i64>().ok()).flatten()
            .filter(|&end| end > telemetry.unix_secs)
            .map(|end| (now + Duration::from_secs((end - telemetry.unix_secs) as u64), end));
        let wake_dur = if let Some(ref t) = tree { slot.last_refresh_secs = t.next_refresh_secs.max(1); Some(Duration::from_secs(slot.last_refresh_secs)) }
            else if eval.trap.is_some() { Some(Duration::from_secs(slot.last_refresh_secs.clamp(15, 300))) } else { None };
        let combined = match (wake_dur, slot.background_deadline) {
            (Some(d), Some((bg, _))) => Some((now + d).min(bg)), (Some(d), None) => Some(now + d), (None, Some((bg, _))) => Some(bg), (None, None) => None,
        };
        if let Some(dl) = combined { next_wakes.insert(instance_id, dl); } else { next_wakes.remove(&instance_id); }
        let dev_snapshot = make_dev(&health, kv_store.bytes_used(&ns));
        WidgetInstanceUpdate {
            instance_id, generation: slot.generation, size: effective_size, manifest: Some((*compiled.manifest).clone()),
            tree: tree.map(Arc::new), health, actions: eval.actions, dev_snapshot,
        }
    } else {
        let health = WidgetHealthState::CompileError(slot.compile_errors.clone());
        WidgetInstanceUpdate {
            instance_id, generation: slot.generation, size: effective_size, manifest: None, tree: None, health: health.clone(),
            actions: Vec::new(), dev_snapshot: make_dev(&health, 0),
        }
    }
}
