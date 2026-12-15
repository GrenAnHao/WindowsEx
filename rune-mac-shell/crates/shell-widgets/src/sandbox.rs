use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rune_script::alloc::limit;
use rune_script::runtime::{Object, VmError, budget};
use rune_script::{ToValue, Value, Vm};
use shell_widget_ir::{
    KeyedWidgetNode, StackFrame, TrapKind, WidgetNode, WidgetRuntimeTrap, WidgetSize,
    WidgetStressKind, WidgetTree,
};

use crate::compiler::CompiledWidget;
use crate::host::{HostAction, HostExecContext, HostLogBuffer, HostTelemetrySnapshot, SwrNetService, WidgetKvStore};
use crate::ir_decode::decode_widget_tree;

/// Per-execution bytecode budget (`250,000` ops) guarding against infinite loops.
pub const WIDGET_OP_BUDGET: usize = 250_000;
/// Per-execution Rune heap allocation cap (`4 MiB`).
pub const WIDGET_HEAP_LIMIT_BYTES: usize = 4 * 1024 * 1024;

/// Result of a single sandboxed `render(ctx)` or `on_action(ctx, slot_id)` evaluation.
#[derive(Clone, Debug)]
pub struct SandboxEvalResult {
    pub tree: Option<WidgetTree>,
    pub trap: Option<WidgetRuntimeTrap>,
    pub actions: Vec<HostAction>,
    pub render_us: u64,
}

/// Parameters controlling an isolated widget invocation.
pub struct SandboxEvalRequest<'a> {
    pub compiled: &'a CompiledWidget,
    pub instance_id: u64,
    pub generation: u64,
    pub size: WidgetSize,
    pub dev_mode: bool,
    pub stress_once: Option<WidgetStressKind>,
    pub telemetry: Arc<HostTelemetrySnapshot>,
    pub settings: Arc<BTreeMap<String, String>>,
    pub kv_store: Arc<WidgetKvStore>,
    pub net_service: Arc<SwrNetService>,
    pub logs: HostLogBuffer,
    pub action_slot: Option<&'a str>,
}

/// Evaluates `on_action(ctx, slot_id)` (when `action_slot` is `Some`) followed by `render(ctx)`
/// inside strict instruction budget (`250k`) + heap allocation (`4 MiB`) bounds.
pub fn eval_widget_sandboxed(req: SandboxEvalRequest<'_>) -> SandboxEvalResult {
    let start = Instant::now();
    let actions_out = Arc::new(Mutex::new(Vec::new()));
    let locale = req.telemetry.locale.clone();
    let dark_mode = req.telemetry.dark_mode;
    let reduce_transparency = req.telemetry.reduce_transparency;
    let exec_ctx = HostExecContext {
        instance_id: req.instance_id,
        generation: req.generation,
        dev_mode: req.dev_mode,
        manifest: Arc::clone(&req.compiled.manifest),
        telemetry: req.telemetry,
        settings: req.settings,
        actions_out: Arc::clone(&actions_out),
        logs: req.logs.clone(),
        kv_store: req.kv_store,
        net_service: req.net_service,
    };

    if let Some(cap) = &req.compiled.capture_io {
        let _ = cap.drain_utf8();
    }
    {
        let mut guard = req
            .compiled
            .exec_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some(exec_ctx);
    }

    let result = if req.stress_once == Some(WidgetStressKind::InfiniteLoopBudget) {
        trigger_budget_stress_trap(req.compiled)
    } else {
        execute_widget_entry(
            req.compiled,
            req.size,
            req.instance_id,
            req.generation,
            &locale,
            dark_mode,
            reduce_transparency,
            req.action_slot,
        )
    };

    {
        let mut guard = req
            .compiled
            .exec_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = None;
    }

    if let Some(cap) = &req.compiled.capture_io
        && let Ok(text) = cap.drain_utf8()
        && !text.is_empty()
    {
        req.logs.push_capture_io_text(&text);
    }

    let render_us = start.elapsed().as_micros() as u64;
    let actions = actions_out.lock().map(|g| g.clone()).unwrap_or_default();

    match result {
        Ok(val) => match decode_widget_tree(
            val,
            &req.compiled.manifest,
            req.size,
            req.instance_id,
            req.generation,
            &req.logs,
        ) {
            Ok(mut tree) => {
                if req.stress_once == Some(WidgetStressKind::TextCutOverflow) {
                    apply_text_cut_stress(&mut tree.root);
                }
                SandboxEvalResult {
                    tree: Some(tree),
                    trap: None,
                    actions,
                    render_us,
                }
            }
            Err(reason) => SandboxEvalResult {
                tree: None,
                trap: Some(WidgetRuntimeTrap {
                    kind: TrapKind::InvalidIr,
                    message: reason,
                    frames: Vec::new(),
                    ops_used: 0,
                    heap_bytes: 0,
                }),
                actions,
                render_us,
            },
        },
        Err(trap) => SandboxEvalResult {
            tree: None,
            trap: Some(trap),
            actions,
            render_us,
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_widget_entry(
    compiled: &CompiledWidget,
    size: WidgetSize,
    instance_id: u64,
    generation: u64,
    locale: &str,
    dark_mode: bool,
    reduce_transparency: bool,
    action_slot: Option<&str>,
) -> Result<Value, WidgetRuntimeTrap> {
    let ctx_action = build_script_ctx_object(
        size,
        instance_id,
        generation,
        compiled.debug_info_enabled,
        locale,
        dark_mode,
        reduce_transparency,
    );
    let ctx_render = build_script_ctx_object(
        size,
        instance_id,
        generation,
        compiled.debug_info_enabled,
        locale,
        dark_mode,
        reduce_transparency,
    );

    let mut heap_used = 0usize;
    let outcome = budget::with(
        WIDGET_OP_BUDGET,
        limit::with(WIDGET_HEAP_LIMIT_BYTES, || {
            let mut vm = Vm::new(Arc::clone(&compiled.runtime), Arc::clone(&compiled.unit));
            if let Some(slot_id) = action_slot
                && compiled.has_on_action
            {
                let res = run_vm_call(
                    &mut vm,
                    &["on_action"],
                    (ctx_action, slot_id.to_string()),
                    &compiled.sources,
                    &compiled.source_text,
                );
                if res.is_err() {
                    heap_used = WIDGET_HEAP_LIMIT_BYTES.saturating_sub(limit::get());
                    return res;
                }
            }
            let res = run_vm_call(
                &mut vm,
                &["render"],
                (ctx_render,),
                &compiled.sources,
                &compiled.source_text,
            );
            heap_used = WIDGET_HEAP_LIMIT_BYTES.saturating_sub(limit::get());
            res
        }),
    )
    .call();

    outcome.map_err(|mut trap| {
        trap.heap_bytes = trap.heap_bytes.max(heap_used);
        trap
    })
}

fn run_vm_call<T>(
    vm: &mut Vm,
    entry: &[&str],
    args: T,
    sources: &rune_script::Sources,
    source_text: &str,
) -> Result<Value, WidgetRuntimeTrap>
where
    T: rune_script::runtime::GuardedArgs + rune_script::runtime::Args,
{
    let mut exec = vm
        .execute(entry, args)
        .map_err(|e| vm_error_to_trap(&e, None, 0, Some(sources), source_text))?;
    match exec.complete().into_result() {
        Ok(val) => Ok(val),
        Err(err) => Err(vm_error_to_trap(
            &err,
            Some(exec.vm()),
            0,
            Some(sources),
            source_text,
        )),
    }
}

fn trigger_budget_stress_trap(compiled: &CompiledWidget) -> Result<Value, WidgetRuntimeTrap> {
    Err(WidgetRuntimeTrap {
        kind: TrapKind::BudgetExceeded,
        message: format!(
            "Halted after exhausting {WIDGET_OP_BUDGET} VM instruction budget in `{}` (Dev Stress Injection)",
            compiled.script_name
        ),
        frames: vec![StackFrame {
            function: "render".to_string(),
            file: compiled.script_name.clone(),
            line: 1,
            col: 1,
        }],
        ops_used: WIDGET_OP_BUDGET,
        heap_bytes: 0,
    })
}

fn build_script_ctx_object(
    size: WidgetSize,
    instance_id: u64,
    generation: u64,
    dev_mode: bool,
    locale: &str,
    dark_mode: bool,
    reduce_transparency: bool,
) -> Object {
    let (w, h) = size.dimensions_dip();
    let mut obj = Object::new();
    let _ = obj.insert(
        "size".try_into().unwrap(),
        size.as_str_id().to_value().unwrap(),
    );
    let _ = obj.insert("width".try_into().unwrap(), (w as f64).to_value().unwrap());
    let _ = obj.insert("height".try_into().unwrap(), (h as f64).to_value().unwrap());
    let _ = obj.insert(
        "instance_id".try_into().unwrap(),
        (instance_id as i64).to_value().unwrap(),
    );
    let _ = obj.insert(
        "generation".try_into().unwrap(),
        (generation as i64).to_value().unwrap(),
    );
    let _ = obj.insert("dev_mode".try_into().unwrap(), dev_mode.to_value().unwrap());
    let _ = obj.insert("locale".try_into().unwrap(), locale.to_value().unwrap());
    let _ = obj.insert("dark_mode".try_into().unwrap(), dark_mode.to_value().unwrap());
    let _ = obj.insert(
        "reduce_transparency".try_into().unwrap(),
        reduce_transparency.to_value().unwrap(),
    );
    obj
}

fn vm_error_to_trap(
    err: &VmError,
    vm_opt: Option<&Vm>,
    heap_bytes: usize,
    sources_opt: Option<&rune_script::Sources>,
    source_text: &str,
) -> WidgetRuntimeTrap {
    let raw_msg = err.to_string();
    let lower = raw_msg.to_ascii_lowercase();
    let kind = if lower.contains("limited") {
        TrapKind::BudgetExceeded
    } else if lower.contains("alloc")
        || lower.contains("memory")
        || lower.contains("capacity overflow")
    {
        TrapKind::AllocLimitExceeded
    } else if lower.contains("permission denied") {
        TrapKind::PermissionDenied
    } else {
        TrapKind::RuntimeError
    };

    let frames = if let Some(loc) = err.first_location() {
        extract_frames_from_location(&loc.unit, loc.ip, &loc.frames, sources_opt)
    } else if let Some(vm) = vm_opt {
        extract_frames_from_location(vm.unit(), vm.last_ip(), vm.call_frames(), sources_opt)
    } else {
        Vec::new()
    };

    let message = enrich_missing_index_message(&raw_msg, &frames, source_text);

    WidgetRuntimeTrap {
        kind,
        message,
        frames,
        ops_used: if kind == TrapKind::BudgetExceeded {
            WIDGET_OP_BUDGET
        } else {
            0
        },
        heap_bytes,
    }
}

fn enrich_missing_index_message(
    raw_msg: &str,
    frames: &[StackFrame],
    source_text: &str,
) -> String {
    if !raw_msg.contains("Missing index by static string slot") {
        return raw_msg.to_string();
    }
    let Some(line_num) = frames.first().map(|f| f.line).filter(|&l| l > 0) else {
        return raw_msg.to_string();
    };
    let Some(line_src) = source_text
        .lines()
        .nth((line_num - 1) as usize)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return raw_msg.to_string();
    };
    format!("{raw_msg} (line {line_num}: {line_src})")
}

fn extract_frames_from_location(
    unit: &rune_script::Unit,
    ip: usize,
    frames: &[rune_script::runtime::CallFrame],
    sources_opt: Option<&rune_script::Sources>,
) -> Vec<StackFrame> {
    let Some(debug_info) = unit.debug_info() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for frame_ip in [ip].into_iter().chain(frames.iter().rev().map(|f| f.ip)) {
        if let Some(inst) = debug_info.instruction_at(frame_ip) {
            let fn_name = debug_info
                .function_at(frame_ip)
                .map(|(_, sig)| sig.path.to_string())
                .unwrap_or_else(|| "<widget>".to_string());
            let (file, line, col) = if let Some(src) = sources_opt.and_then(|s| s.get(inst.source_id)) {
                let (zl, zc) = src.pos_to_utf8_linecol(inst.span.start.into_usize());
                (src.name().to_string(), zl as u32 + 1, zc as u32 + 1)
            } else {
                (
                    format!("{:?}", inst.source_id),
                    (inst.span.start.into_usize() as u32).max(1),
                    1,
                )
            };
            out.push(StackFrame {
                function: fn_name,
                file,
                line,
                col,
            });
        }
    }
    out
}

fn apply_text_cut_stress(node: &mut KeyedWidgetNode) {
    match &mut node.node {
        WidgetNode::Text {
            value, max_lines, ..
        } => {
            if !value.starts_with("[STRESS]") {
                *value = format!(
                    "[STRESS] UltraLongUnbrokenDesktopWidgetOverflowDiagnosticPayload_{}",
                    value
                );
                *max_lines = 1;
            }
        }
        WidgetNode::Column { children, .. }
        | WidgetNode::Row { children, .. }
        | WidgetNode::ZStack { children } => {
            if let Some(first) = children.first_mut() {
                apply_text_cut_stress(first);
            }
        }
        WidgetNode::CardSection { child, .. } => apply_text_cut_stress(child),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use rune_script::runtime::Object;
    use rune_script::{ToValue, Vm};
    use shell_widget_ir::WidgetSize;

    use super::*;
    use crate::builtins::find_builtin_source;
    use crate::compile_widget_source;
    use crate::host::{HostExecContext, HostLogBuffer, SwrNetService, WidgetKvStore};

    fn dummy_exec_ctx(compiled: &CompiledWidget) -> HostExecContext {
        HostExecContext {
            instance_id: 1,
            generation: 1,
            dev_mode: compiled.debug_info_enabled,
            manifest: Arc::clone(&compiled.manifest),
            telemetry: Arc::new(HostTelemetrySnapshot::default()),
            settings: Arc::new(BTreeMap::new()),
            actions_out: Arc::new(Mutex::new(Vec::new())),
            logs: HostLogBuffer::new(compiled.debug_info_enabled),
            kv_store: Arc::new(WidgetKvStore::in_memory()),
            net_service: Arc::new(SwrNetService::new_headless()),
        }
    }

    #[test]
    fn hardened_builtins_render_with_legacy_ctx_omitting_theme_flags() {
        for id in ["weather_air", "photos_memories", "notes_quick"] {
            let src = find_builtin_source(id).expect("builtin widget source exists");
            let compiled = compile_widget_source(&format!("{id}.rn"), id, src, true, None)
                .expect("builtin compiles");
            {
                let mut slot = compiled.exec_slot.lock().unwrap();
                *slot = Some(dummy_exec_ctx(&compiled));
            }
            let mut legacy_ctx = Object::new();
            let _ = legacy_ctx.insert("size".try_into().unwrap(), "small".to_value().unwrap());
            let _ = legacy_ctx.insert("instance_id".try_into().unwrap(), 1_i64.to_value().unwrap());
            let _ = legacy_ctx.insert("generation".try_into().unwrap(), 1_i64.to_value().unwrap());
            let _ = legacy_ctx.insert("dev_mode".try_into().unwrap(), false.to_value().unwrap());
            let _ = legacy_ctx.insert("locale".try_into().unwrap(), "zh-CN".to_value().unwrap());

            let mut vm = Vm::new(Arc::clone(&compiled.runtime), Arc::clone(&compiled.unit));
            let res = run_vm_call(
                &mut vm,
                &["render"],
                (legacy_ctx,),
                &compiled.sources,
                &compiled.source_text,
            );
            assert!(res.is_ok(), "{id} trapped on legacy ctx: {:?}", res.err());
        }
    }

    #[test]
    fn missing_index_trap_includes_source_line_and_exec_slot_recovers_from_poison() {
        let src = "pub fn manifest() { #{ id: \"m\", name: \"M\", sizes: [\"small\"] } }\npub fn render(ctx) {\n    if ctx.nonexistent_flag { ui::tree(ui::glass_bg(), 60, 0.5, ui::text(\"a\", \"ok\", \"body\", 12.0, \"primary\")) } else { ui::tree(ui::glass_bg(), 60, 0.5, ui::text(\"b\", \"no\", \"body\", 12.0, \"primary\")) }\n}\n";
        let compiled = compile_widget_source("m.rn", "m", src, true, None).expect("compiles");

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = compiled.exec_slot.lock().unwrap();
            panic!("poison exec_slot");
        }));

        let res = eval_widget_sandboxed(SandboxEvalRequest {
            compiled: &compiled,
            instance_id: 7,
            generation: 1,
            size: WidgetSize::Small,
            dev_mode: true,
            stress_once: None,
            telemetry: Arc::new(HostTelemetrySnapshot::default()),
            settings: Arc::new(BTreeMap::new()),
            kv_store: Arc::new(WidgetKvStore::in_memory()),
            net_service: Arc::new(SwrNetService::new_headless()),
            logs: HostLogBuffer::new(true),
            action_slot: None,
        });
        let trap = res.trap.expect("missing field access must trap");
        assert!(
            trap.message.contains("Missing index by static string slot")
                && trap.message.contains("line 3: if ctx.nonexistent_flag"),
            "unexpected trap message: {}",
            trap.message
        );
    }
}
