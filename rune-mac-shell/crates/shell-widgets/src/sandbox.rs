use std::cell::RefCell;
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Instant;

use rune_script::alloc::limit;
use rune_script::runtime::{Stack, VmError, budget};
use rune_script::{Value, Vm};
use shell_widget_ir::{
    KeyedWidgetNode, StackFrame, TrapKind, WidgetNode, WidgetRuntimeTrap, WidgetSize,
    WidgetStressKind, WidgetTree,
};

use crate::compiler::CompiledWidget;
use crate::dsl::{DslArena, ScriptCtx};
use crate::host::context::ExecCtxGuard;
use crate::host::{HostAction, HostExecContext, HostLogBuffer, HostTelemetrySnapshot, SwrNetService, WidgetKvStore, WidgetLocale};
use crate::ir_decode::decode_widget_tree;

pub const WIDGET_OP_BUDGET: usize = 250_000;
pub const WIDGET_HEAP_LIMIT_BYTES: usize = 4 * 1024 * 1024;

thread_local! {
    static VM_STACK: RefCell<Option<Stack>> = const { RefCell::new(None) };
    static DSL_ARENA: RefCell<Option<DslArena>> = const { RefCell::new(None) };
}

#[derive(Clone, Debug)]
pub struct SandboxEvalResult {
    pub tree: Option<WidgetTree>, pub trap: Option<WidgetRuntimeTrap>,
    pub actions: Vec<HostAction>, pub render_us: u64, pub read_mask: u16,
}

pub struct SandboxEvalRequest<'a> {
    pub compiled: &'a CompiledWidget, pub instance_id: u64, pub generation: u64,
    pub size: WidgetSize, pub dev_mode: bool, pub stress_once: Option<WidgetStressKind>,
    pub telemetry: Arc<HostTelemetrySnapshot>, pub settings: Arc<BTreeMap<String, String>>,
    pub kv_store: Arc<WidgetKvStore>, pub net_service: Arc<SwrNetService>,
    pub logs: HostLogBuffer, pub action_slot: Option<&'a str>,
}

/// Evaluates `on_action(ctx, slot_id)` (when `action_slot` is `Some`) + `render(ctx)` inside
/// `250k` instruction & `4 MiB` heap budgets with lock-free TLS isolation.
pub fn eval_widget_sandboxed(req: SandboxEvalRequest<'_>) -> SandboxEvalResult {
    let start = Instant::now();
    let (compiled, size, inst_id, gen_id, dev_mode, stress_once, action_slot, logs) = (
        req.compiled, req.size, req.instance_id, req.generation, req.dev_mode, req.stress_once, req.action_slot, req.logs,
    );
    let tel_ref = Arc::clone(&req.telemetry);
    let locale_enum = WidgetLocale::from_tag(&tel_ref.locale);
    if let Some(cap) = &compiled.capture_io { let _ = cap.drain_utf8(); }
    let mut dsl_arena = DSL_ARENA.with_borrow_mut(|slot| slot.take()).unwrap_or_else(DslArena::with_default_capacity);
    dsl_arena.reset_for_eval();
    let guard = ExecCtxGuard::push(HostExecContext {
        instance_id: inst_id, generation: gen_id, dev_mode, manifest: Arc::clone(&compiled.manifest),
        telemetry: req.telemetry, settings: req.settings, actions_out: Vec::new(),
        logs: logs.clone(), kv_store: req.kv_store, net_service: req.net_service,
        read_mask: 0, locale: locale_enum, kv_namespace: None, kv_known_empty: None, perm_mask: compiled.perm_mask, dsl_arena,
    });
    let result = if stress_once == Some(WidgetStressKind::InfiniteLoopBudget) {
        Err(WidgetRuntimeTrap {
            kind: TrapKind::BudgetExceeded,
            message: format!("Halted after exhausting {WIDGET_OP_BUDGET} VM instruction budget in `{}` (Dev Stress Injection)", compiled.script_name),
            frames: vec![StackFrame { function: "render".into(), file: compiled.script_name.clone(), line: 1, col: 1 }],
            ops_used: WIDGET_OP_BUDGET, heap_bytes: 0,
        })
    } else {
        catch_unwind(AssertUnwindSafe(|| execute_widget_entry(compiled, size, inst_id, gen_id, &tel_ref, action_slot)))
            .unwrap_or_else(|_| Err(WidgetRuntimeTrap { kind: TrapKind::RuntimeError, message: "widget runtime caught internal panic".into(), frames: Vec::new(), ops_used: 0, heap_bytes: 0 }))
    };
    let (read_mask, actions, mut dsl_arena) = guard.take_result_and_restore();
    if let Some(cap) = &compiled.capture_io && let Ok(text) = cap.drain_utf8() && !text.is_empty() {
        logs.push_capture_io_text(&text);
    }
    let render_us = start.elapsed().as_micros() as u64;
    let (tree, trap) = match result {
        Ok(val) => match decode_widget_tree(val, &mut dsl_arena, &compiled.manifest, size, inst_id, gen_id, &logs) {
            Ok(mut tree) => { if stress_once == Some(WidgetStressKind::TextCutOverflow) { apply_text_cut_stress(&mut tree.root); } (Some(tree), None) }
            Err(message) => (None, Some(WidgetRuntimeTrap { kind: TrapKind::InvalidIr, message, frames: Vec::new(), ops_used: 0, heap_bytes: 0 })),
        },
        Err(t) => (None, Some(t)),
    };
    dsl_arena.clear();
    if dsl_arena.nodes.capacity() <= 2048 && dsl_arena.children.capacity() <= 2048 {
        DSL_ARENA.with_borrow_mut(|slot| *slot = Some(dsl_arena));
    }
    SandboxEvalResult { tree, trap, actions, render_us, read_mask }
}

fn execute_widget_entry(
    compiled: &CompiledWidget, size: WidgetSize, instance_id: u64, generation: u64,
    telemetry: &Arc<HostTelemetrySnapshot>, action_slot: Option<&str>,
) -> Result<Value, WidgetRuntimeTrap> {
    let mut heap_used = 0usize;
    let ctx_r = ScriptCtx { size, instance_id: instance_id as i64, generation: generation as i64, dev_mode: compiled.debug_info_enabled, telemetry: Arc::clone(telemetry) };
    budget::with(WIDGET_OP_BUDGET, limit::with(WIDGET_HEAP_LIMIT_BYTES, || {
        let stack = VM_STACK.with_borrow_mut(|slot| slot.take()).unwrap_or_default();
        let mut vm = Vm::with_stack(Arc::clone(&compiled.runtime), Arc::clone(&compiled.unit), stack);
        if let Some(slot_id) = action_slot && let Some(action_hash) = compiled.on_action_hash {
            let ctx_a = ctx_r.clone();
            if let Err(err) = run_vm_call(&mut vm, action_hash, (ctx_a, slot_id.to_string()), &compiled.sources, &compiled.source_text) {
                heap_used = WIDGET_HEAP_LIMIT_BYTES.saturating_sub(limit::get());
                return Err(err);
            }
        }
        let res = run_vm_call(&mut vm, compiled.render_hash, (ctx_r,), &compiled.sources, &compiled.source_text);
        heap_used = WIDGET_HEAP_LIMIT_BYTES.saturating_sub(limit::get());
        if res.is_ok() { vm.clear(); VM_STACK.with_borrow_mut(|slot| *slot = Some(std::mem::take(vm.stack_mut()))); }
        res
    })).call().map_err(|mut t| { t.heap_bytes = t.heap_bytes.max(heap_used); t })
}

fn run_vm_call<T: rune_script::runtime::GuardedArgs + rune_script::runtime::Args>(
    vm: &mut Vm, entry: impl rune_script::ToTypeHash, args: T, sources: &rune_script::Sources, source_text: &str,
) -> Result<Value, WidgetRuntimeTrap> {
    let mut exec = vm.execute(entry, args).map_err(|e| vm_error_to_trap(&e, None, limit::get(), Some(sources), source_text))?;
    match exec.complete().into_result() {
        Ok(val) => Ok(val),
        Err(err) => Err(vm_error_to_trap(&err, Some(exec.vm()), limit::get(), Some(sources), source_text)),
    }
}

fn normalize_missing_slot_msg(mut msg: String) -> String {
    if let Some(s) = msg.find("Field `")
        && let Some((fld, rest)) = msg[s + 7..].split_once("` not available on `")
        && let Some((_, after)) = rest.split_once('`')
    {
        msg = format!("{}Missing index by static string slot `{fld}`{after}", &msg[..s]);
    } else if let Some(s) = msg.find("Missing field `")
        && let Some((fld, rest)) = msg[s + 15..].split_once("` on `")
        && let Some((_, after)) = rest.split_once('`')
    {
        msg = format!("{}Missing index by static string slot `{fld}`{after}", &msg[..s]);
    }
    msg
}

fn vm_error_to_trap(err: &VmError, vm_opt: Option<&Vm>, limit_rem: usize, sources_opt: Option<&rune_script::Sources>, source_text: &str) -> WidgetRuntimeTrap {
    let raw_msg = err.to_string();
    let lower = raw_msg.to_ascii_lowercase();
    let (kind, msg) = if let Some(rest) = raw_msg.strip_prefix("invalid_ir: ") { (TrapKind::InvalidIr, rest.into()) }
        else if let Some(idx) = raw_msg.find("invalid_ir: ") { (TrapKind::InvalidIr, raw_msg[idx + 12..].into()) }
        else if lower.contains("limited") { (TrapKind::BudgetExceeded, raw_msg.clone()) }
        else if limit_rem == 0 || lower.contains("failed to allocate") || lower.contains("alloc limit exceeded") || lower.contains("capacity overflow") {
            (TrapKind::AllocLimitExceeded, raw_msg.clone())
        }
        else if lower.contains("permission denied") { (TrapKind::PermissionDenied, raw_msg.clone()) }
        else { (TrapKind::RuntimeError, raw_msg.clone()) };
    let frames = if let Some(loc) = err.first_location() { extract_frames(&loc.unit, loc.ip, &loc.frames, sources_opt) }
        else if let Some(vm) = vm_opt { extract_frames(vm.unit(), vm.last_ip(), vm.call_frames(), sources_opt) }
        else { Vec::new() };
    let msg = normalize_missing_slot_msg(msg);
    let message = if msg.contains("Missing index by static string slot")
        && let Some(ln) = frames.first().map(|f| f.line).filter(|&l| l > 0)
        && let Some(src) = source_text.lines().nth((ln - 1) as usize).map(str::trim).filter(|s| !s.is_empty())
    {
        format!("{msg} (line {ln}: {src})")
    } else { msg };
    WidgetRuntimeTrap { kind, message, frames, ops_used: if kind == TrapKind::BudgetExceeded { WIDGET_OP_BUDGET } else { 0 }, heap_bytes: WIDGET_HEAP_LIMIT_BYTES.saturating_sub(limit_rem) }
}

fn extract_frames(unit: &rune_script::Unit, ip: usize, frames: &[rune_script::runtime::CallFrame], sources_opt: Option<&rune_script::Sources>) -> Vec<StackFrame> {
    let Some(debug_info) = unit.debug_info() else { return Vec::new(); };
    [ip].into_iter().chain(frames.iter().rev().map(|f| f.ip)).filter_map(|fip| {
        let inst = debug_info.instruction_at(fip)?;
        let fn_name = debug_info.function_at(fip).map_or_else(|| "<widget>".into(), |(_, s)| s.path.to_string());
        let (file, line, col) = sources_opt.and_then(|s| s.get(inst.source_id)).map_or_else(
            || (format!("{:?}", inst.source_id), (inst.span.start.into_usize() as u32).max(1), 1),
            |src| { let (zl, zc) = src.pos_to_utf8_linecol(inst.span.start.into_usize()); (src.name().into(), zl as u32 + 1, zc as u32 + 1) },
        );
        Some(StackFrame { function: fn_name, file, line, col })
    }).collect()
}

fn apply_text_cut_stress(node: &mut KeyedWidgetNode) -> bool {
    match &mut node.node {
        WidgetNode::Text { value, max_lines, .. } => {
            if !value.starts_with("[STRESS]") {
                *value = format!("[STRESS] UltraLongUnbrokenDesktopWidgetOverflowDiagnosticPayload_{value}");
                if *max_lines != shell_widget_ir::TEXT_MAX_LINES_MARQUEE { *max_lines = 1; }
            }
            true
        }
        WidgetNode::Column { children, .. } | WidgetNode::Row { children, .. } | WidgetNode::ZStack { children } => children.iter_mut().any(apply_text_cut_stress),
        WidgetNode::CardSection { child, .. } => apply_text_cut_stress(child),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use rune_script::{Vm, runtime::Object};
    use shell_widget_ir::WidgetSize;
    use super::*;
    use crate::{builtins::find_builtin_source, compile_widget_source, host::{ExecCtxGuard, HostExecContext, HostLogBuffer, SwrNetService, WidgetKvStore, WidgetLocale, context::obj_insert}};

    fn dummy_exec_ctx(compiled: &CompiledWidget) -> HostExecContext {
        HostExecContext {
            instance_id: 1, generation: 1, dev_mode: compiled.debug_info_enabled, manifest: Arc::clone(&compiled.manifest),
            telemetry: Arc::new(HostTelemetrySnapshot::default()), settings: Arc::new(BTreeMap::new()),
            actions_out: Vec::new(), logs: HostLogBuffer::new(compiled.debug_info_enabled),
            kv_store: Arc::new(WidgetKvStore::in_memory()), net_service: Arc::new(SwrNetService::new_headless()),
            read_mask: 0, locale: WidgetLocale::ZhCn, kv_namespace: None, kv_known_empty: None, perm_mask: crate::host::context::compute_perm_mask(&compiled.manifest.permissions), dsl_arena: DslArena::default(),
        }
    }

    #[test]
    fn hardened_builtins_render_with_legacy_ctx_omitting_theme_flags() {
        for id in ["weather_air", "photos_memories", "notes_quick"] {
            let compiled = compile_widget_source(&format!("{id}.rn"), id, find_builtin_source(id).unwrap(), true, None).unwrap();
            let _g = ExecCtxGuard::push(dummy_exec_ctx(&compiled));
            let mut ctx = Object::new();
            for (k, v) in [("size", "small"), ("locale", "zh-CN")] { obj_insert(&mut ctx, k, v).unwrap(); }
            for (k, v) in [("instance_id", 1_i64), ("generation", 1_i64)] { obj_insert(&mut ctx, k, v).unwrap(); }
            obj_insert(&mut ctx, "dev_mode", false).unwrap();
            let mut vm = Vm::new(Arc::clone(&compiled.runtime), Arc::clone(&compiled.unit));
            assert!(run_vm_call(&mut vm, ["render"], (ctx,), &compiled.sources, &compiled.source_text).is_ok());
        }
    }

    #[test]
    fn missing_index_trap_includes_source_line_and_tls_guard_recovers_on_panic() {
        let src = "pub fn manifest() { #{ id: \"m\", name: \"M\", sizes: [\"small\"] } }\npub fn render(ctx) {\n    if ctx.nonexistent_flag { ui::tree(ui::glass_bg(), 60, 0.5, ui::text(\"a\", \"ok\", \"body\", 12.0, \"primary\")) } else { ui::tree(ui::glass_bg(), 60, 0.5, ui::text(\"b\", \"no\", \"body\", 12.0, \"primary\")) }\n}\n";
        let compiled = compile_widget_source("m.rn", "m", src, true, None).unwrap();
        let _ = catch_unwind(AssertUnwindSafe(|| { let _g = ExecCtxGuard::push(dummy_exec_ctx(&compiled)); panic!("panic inside TLS guard"); }));
        let res = eval_widget_sandboxed(SandboxEvalRequest {
            compiled: &compiled, instance_id: 7, generation: 1, size: WidgetSize::Small, dev_mode: true, stress_once: None,
            telemetry: Arc::new(HostTelemetrySnapshot::default()), settings: Arc::new(BTreeMap::new()),
            kv_store: Arc::new(WidgetKvStore::in_memory()), net_service: Arc::new(SwrNetService::new_headless()), logs: HostLogBuffer::new(true), action_slot: None,
        });
        let trap = res.trap.expect("missing field access must trap");
        assert!(trap.message.contains("Missing index by static string slot") && trap.message.contains("line 3: if ctx.nonexistent_flag"));
    }
}
