use std::sync::{Arc, Mutex};

use rune_script::alloc::limit;
use rune_script::ast::Spanned;
use rune_script::diagnostics::{Diagnostic, FatalDiagnosticKind};
use rune_script::modules::capture_io::{self, CaptureIo};
use rune_script::runtime::{RuntimeContext, budget};
use rune_script::{Context, Diagnostics, Options, Source, Sources, Unit, Vm};
use shell_widget_ir::{WidgetCompileError, WidgetManifest};

use crate::dsl::install_ui_dsl_module;
use crate::host::{
    HostExecSlot, HostLogBuffer, install_action_modules, install_clipboard_module,
    install_compute_module, install_config_module, install_i18n_module,
    install_log_and_noop_io_modules, install_net_module, install_photos_module,
    install_storage_module, install_telemetry_modules, install_weather_module,
};
use crate::manifest::decode_manifest_value;

const MANIFEST_OP_BUDGET: usize = 50_000;
const MANIFEST_HEAP_LIMIT_BYTES: usize = 1024 * 1024;

/// Compiled widget bytecode + bound sandbox context ready for fast per-tick VM reuse.
pub struct CompiledWidget {
    pub script_name: String,
    pub source_text: String,
    pub unit: Arc<Unit>,
    pub sources: Arc<Sources>,
    pub runtime: Arc<RuntimeContext>,
    pub exec_slot: HostExecSlot,
    pub capture_io: Option<CaptureIo>,
    pub manifest: Arc<WidgetManifest>,
    pub has_on_action: bool,
    pub debug_info_enabled: bool,
}

/// Compiles a `.rn` widget script inside the isolated sandbox Context (zero fs/process/tokio)
/// and extracts structured [`WidgetCompileError`] line/col diagnostics + source snippets on failure.
pub fn compile_widget_source(
    script_name: &str,
    fallback_id: &str,
    source_text: &str,
    dev_mode: bool,
    log_buf: Option<&HostLogBuffer>,
) -> Result<CompiledWidget, Vec<WidgetCompileError>> {
    let exec_slot: HostExecSlot = Arc::new(Mutex::new(None));
    let capture_io = dev_mode.then(CaptureIo::new);

    let ctx = build_sandbox_context(
        exec_slot.clone(),
        log_buf.cloned(),
        capture_io.as_ref(),
        dev_mode,
    )
    .map_err(|msg| vec![fallback_compile_err(script_name, source_text, msg)])?;

    let mut sources = Sources::new();
    let src = Source::new(script_name, source_text)
        .map_err(|e| vec![fallback_compile_err(script_name, source_text, e.to_string())])?;
    sources
        .insert(src)
        .map_err(|e| vec![fallback_compile_err(script_name, source_text, e.to_string())])?;

    let debug_info_enabled = dev_mode;
    let mut options = Options::default();
    options.debug_info(debug_info_enabled);

    let mut diagnostics = Diagnostics::new();
    let unit = rune_script::prepare(&mut sources)
        .with_context(&ctx)
        .with_options(&options)
        .with_diagnostics(&mut diagnostics)
        .build()
        .map_err(|_| extract_compile_errors(&diagnostics, &sources, script_name, source_text))?;

    let unit = Arc::new(unit);
    let runtime = Arc::new(
        ctx.runtime()
            .map_err(|e| vec![fallback_compile_err(script_name, source_text, e.to_string())])?,
    );

    let manifest = eval_manifest(&unit, &runtime, fallback_id, log_buf)
        .map_err(|msg| vec![fallback_compile_err(script_name, source_text, msg)])?;
    let has_on_action = Vm::new(Arc::clone(&runtime), Arc::clone(&unit))
        .lookup_function(["on_action"])
        .is_ok();

    Ok(CompiledWidget {
        script_name: script_name.to_string(),
        source_text: source_text.to_string(),
        unit,
        sources: Arc::new(sources),
        runtime,
        exec_slot,
        capture_io,
        manifest: Arc::new(manifest),
        has_on_action,
        debug_info_enabled,
    })
}

fn build_sandbox_context(
    exec_slot: HostExecSlot,
    log_buf: Option<HostLogBuffer>,
    capture_io: Option<&CaptureIo>,
    dev_mode: bool,
) -> Result<Context, String> {
    let mut ctx = Context::with_config(false).map_err(|e| e.to_string())?;
    ctx.install(rune_script_modules::json::module(false).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    ctx.install(rune_script_modules::toml::module(false).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    ctx.install(rune_script_modules::base64::module(false).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    ctx.install(rune_script_modules::rand::module(false).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;

    if let Some(cap) = capture_io {
        ctx.install(capture_io::module(cap).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    }
    install_log_and_noop_io_modules(&mut ctx, exec_slot.clone(), log_buf, dev_mode)
        .map_err(|e| e.to_string())?;
    install_telemetry_modules(&mut ctx, exec_slot.clone()).map_err(|e| e.to_string())?;
    install_action_modules(&mut ctx, exec_slot.clone()).map_err(|e| e.to_string())?;
    install_clipboard_module(&mut ctx, exec_slot.clone()).map_err(|e| e.to_string())?;
    install_net_module(&mut ctx, exec_slot.clone()).map_err(|e| e.to_string())?;
    install_weather_module(&mut ctx, exec_slot.clone()).map_err(|e| e.to_string())?;
    install_config_module(&mut ctx, exec_slot.clone()).map_err(|e| e.to_string())?;
    install_storage_module(&mut ctx, exec_slot.clone()).map_err(|e| e.to_string())?;
    install_compute_module(&mut ctx, exec_slot.clone()).map_err(|e| e.to_string())?;
    install_i18n_module(&mut ctx, exec_slot.clone()).map_err(|e| e.to_string())?;
    install_photos_module(&mut ctx, exec_slot).map_err(|e| e.to_string())?;
    install_ui_dsl_module(&mut ctx).map_err(|e| e.to_string())?;
    Ok(ctx)
}

fn eval_manifest(
    unit: &Arc<Unit>,
    runtime: &Arc<RuntimeContext>,
    fallback_id: &str,
    log_buf: Option<&HostLogBuffer>,
) -> Result<WidgetManifest, String> {
    let call_res = budget::with(
        MANIFEST_OP_BUDGET,
        limit::with(MANIFEST_HEAP_LIMIT_BYTES, || {
            let mut vm = Vm::new(Arc::clone(runtime), Arc::clone(unit));
            vm.call(["manifest"], ())
        }),
    )
    .call();

    let val = call_res.map_err(|e| format!("manifest() execution failed: {e}"))?;
    decode_manifest_value(val, fallback_id, log_buf)
}

fn extract_compile_errors(
    diagnostics: &Diagnostics,
    sources: &Sources,
    script_name: &str,
    source_text: &str,
) -> Vec<WidgetCompileError> {
    let mut out = Vec::new();
    for diag in diagnostics.diagnostics() {
        let Diagnostic::Fatal(fatal) = diag else {
            continue;
        };
        let (line, col) = match fatal.kind() {
            FatalDiagnosticKind::CompileError(err) => {
                let span = err.span();
                if let Some(src) = sources.get(fatal.source_id()) {
                    let (z_line, z_col) = src.pos_to_utf8_linecol(span.start.into_usize());
                    (z_line as u32 + 1, z_col as u32 + 1)
                } else {
                    (1, 1)
                }
            }
            _ => (1, 1),
        };
        let file = sources
            .get(fatal.source_id())
            .map(|s| s.name().to_string())
            .unwrap_or_else(|| script_name.to_string());
        out.push(WidgetCompileError {
            file,
            line,
            col,
            message: fatal.to_string(),
            snippet_lines: extract_snippet_lines(source_text, line),
        });
    }
    if out.is_empty() {
        out.push(fallback_compile_err(
            script_name,
            source_text,
            "compilation failed with unknown diagnostic".to_string(),
        ));
    }
    out
}

fn fallback_compile_err(file: &str, src: &str, message: String) -> WidgetCompileError {
    WidgetCompileError {
        file: file.to_string(),
        line: 1,
        col: 1,
        message,
        snippet_lines: extract_snippet_lines(src, 1),
    }
}

/// Extracts up to 3 surrounding 1-based source lines for Dev Inspector context display.
pub fn extract_snippet_lines(source_text: &str, target_line: u32) -> Vec<(u32, String)> {
    let start = target_line.saturating_sub(1).max(1);
    let end = target_line.saturating_add(1);
    source_text
        .lines()
        .enumerate()
        .filter_map(|(idx, text)| {
            let line_no = idx as u32 + 1;
            (line_no >= start && line_no <= end).then(|| (line_no, text.to_string()))
        })
        .collect()
}
