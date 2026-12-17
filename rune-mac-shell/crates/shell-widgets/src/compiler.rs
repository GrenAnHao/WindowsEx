use std::sync::{Arc, OnceLock};

use rune_script::alloc::limit;
use rune_script::ast::Spanned;
use rune_script::diagnostics::{Diagnostic, FatalDiagnosticKind};
use rune_script::modules::capture_io::{self, CaptureIo};
use rune_script::runtime::RuntimeContext;
use rune_script::runtime::budget;
use rune_script::{Context, Diagnostics, Hash, Options, Source, Sources, Unit, Vm};
use shell_widget_ir::{WidgetCompileError, WidgetManifest};

use crate::dsl::install_ui_dsl_module;
use crate::host::context::{FallbackLogGuard, compute_perm_mask};
use crate::host::{
    HostLogBuffer, install_action_modules, install_clipboard_module, install_compute_module,
    install_config_module, install_i18n_module, install_log_and_noop_io_modules,
    install_net_module, install_photos_module, install_storage_module, install_telemetry_modules,
    install_weather_module,
};
use crate::manifest::decode_manifest_value;

const MANIFEST_OP_BUDGET: usize = 50_000;
const MANIFEST_HEAP_LIMIT_BYTES: usize = 1024 * 1024;
static PROD_ENV: OnceLock<Result<(Context, Arc<RuntimeContext>), String>> = OnceLock::new();

pub struct CompiledWidget {
    pub script_name: String,
    pub source_text: String,
    pub unit: Arc<Unit>,
    pub sources: Arc<Sources>,
    pub runtime: Arc<RuntimeContext>,
    pub capture_io: Option<CaptureIo>,
    pub manifest: Arc<WidgetManifest>,
    pub has_on_action: bool,
    pub render_hash: Hash,
    pub on_action_hash: Option<Hash>,
    pub perm_mask: u16,
    pub debug_info_enabled: bool,
}

pub fn compile_widget_source(
    script_name: &str, fallback_id: &str, source_text: &str, dev_mode: bool, log_buf: Option<&HostLogBuffer>,
) -> Result<CompiledWidget, Vec<WidgetCompileError>> {
    let owned_dev_env;
    let mut capture_io = None;
    let (ctx, runtime) = if dev_mode {
        let cap = CaptureIo::new();
        let (c, rt) = build_sandbox_context(Some(&cap), true).map_err(|m| vec![fb_err(script_name, source_text, m)])?;
        capture_io = Some(cap);
        owned_dev_env = Some((c, rt));
        let (c, rt) = owned_dev_env.as_ref().expect("just initialized");
        (c, Arc::clone(rt))
    } else {
        match PROD_ENV.get_or_init(|| build_sandbox_context(None, false)) {
            Ok((c, rt)) => (c, Arc::clone(rt)),
            Err(m) => return Err(vec![fb_err(script_name, source_text, m.clone())]),
        }
    };

    let mut sources = Sources::new();
    let src = Source::new(script_name, source_text).map_err(|e| vec![fb_err(script_name, source_text, e.to_string())])?;
    sources.insert(src).map_err(|e| vec![fb_err(script_name, source_text, e.to_string())])?;

    let mut options = Options::default();
    options.debug_info(dev_mode);
    let mut diagnostics = Diagnostics::new();
    let unit = rune_script::prepare(&mut sources).with_context(ctx).with_options(&options).with_diagnostics(&mut diagnostics)
        .build().map_err(|_| extract_compile_errors(&diagnostics, &sources, script_name, source_text))?;
    let unit = Arc::new(unit);

    let manifest = eval_manifest(&unit, &runtime, fallback_id, log_buf).map_err(|m| vec![fb_err(script_name, source_text, m)])?;
    let has_on_action = Vm::new(Arc::clone(&runtime), Arc::clone(&unit)).lookup_function(["on_action"]).is_ok();
    let render_hash = Hash::type_hash(["render"]);
    let on_action_hash = has_on_action.then(|| Hash::type_hash(["on_action"]));
    let perm_mask = compute_perm_mask(&manifest.permissions);
    Ok(CompiledWidget {
        script_name: script_name.into(), source_text: source_text.into(), unit, sources: Arc::new(sources),
        runtime, capture_io, manifest: Arc::new(manifest), has_on_action, render_hash, on_action_hash, perm_mask, debug_info_enabled: dev_mode,
    })
}

fn build_sandbox_context(capture_io: Option<&CaptureIo>, dev_mode: bool) -> Result<(Context, Arc<RuntimeContext>), String> {
    let mut ctx = Context::with_config(false).map_err(|e| e.to_string())?;
    for m in [
        rune_script_modules::json::module(false), rune_script_modules::toml::module(false),
        rune_script_modules::base64::module(false), rune_script_modules::rand::module(false),
    ] {
        ctx.install(m.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    }
    if let Some(cap) = capture_io {
        ctx.install(capture_io::module(cap).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    }
    for r in [
        install_log_and_noop_io_modules(&mut ctx, dev_mode), install_telemetry_modules(&mut ctx),
        install_action_modules(&mut ctx), install_clipboard_module(&mut ctx), install_net_module(&mut ctx),
        install_weather_module(&mut ctx), install_config_module(&mut ctx), install_storage_module(&mut ctx),
        install_compute_module(&mut ctx), install_i18n_module(&mut ctx), install_photos_module(&mut ctx),
        install_ui_dsl_module(&mut ctx),
    ] {
        r.map_err(|e| e.to_string())?;
    }
    let runtime = Arc::new(ctx.runtime().map_err(|e| e.to_string())?);
    Ok((ctx, runtime))
}

fn eval_manifest(unit: &Arc<Unit>, runtime: &Arc<RuntimeContext>, fallback_id: &str, log_buf: Option<&HostLogBuffer>) -> Result<WidgetManifest, String> {
    let _g = FallbackLogGuard::push(log_buf.cloned());
    let val = budget::with(MANIFEST_OP_BUDGET, limit::with(MANIFEST_HEAP_LIMIT_BYTES, || {
        Vm::new(Arc::clone(runtime), Arc::clone(unit)).call(["manifest"], ())
    })).call().map_err(|e| format!("manifest() execution failed: {e}"))?;
    decode_manifest_value(val, fallback_id, log_buf)
}

fn extract_compile_errors(diags: &Diagnostics, sources: &Sources, script_name: &str, src_text: &str) -> Vec<WidgetCompileError> {
    let mut out: Vec<_> = diags.diagnostics().iter().filter_map(|d| {
        let Diagnostic::Fatal(fatal) = d else { return None; };
        let (line, col) = match fatal.kind() {
            FatalDiagnosticKind::CompileError(err) => sources.get(fatal.source_id()).map_or((1, 1), |src| {
                let (zl, zc) = src.pos_to_utf8_linecol(err.span().start.into_usize());
                (zl as u32 + 1, zc as u32 + 1)
            }),
            _ => (1, 1),
        };
        let file = sources.get(fatal.source_id()).map_or_else(|| script_name.into(), |s| s.name().into());
        Some(WidgetCompileError { file, line, col, message: fatal.to_string(), snippet_lines: extract_snippet_lines(src_text, line) })
    }).collect();
    if out.is_empty() { out.push(fb_err(script_name, src_text, "compilation failed with unknown diagnostic".into())); }
    out
}

fn fb_err(file: &str, src: &str, message: String) -> WidgetCompileError {
    WidgetCompileError { file: file.into(), line: 1, col: 1, message, snippet_lines: extract_snippet_lines(src, 1) }
}

pub fn extract_snippet_lines(source_text: &str, target_line: u32) -> Vec<(u32, String)> {
    let (start, end) = (target_line.saturating_sub(1).max(1), target_line.saturating_add(1));
    source_text.lines().enumerate().filter_map(|(idx, t)| {
        let n = idx as u32 + 1;
        (n >= start && n <= end).then(|| (n, t.into()))
    }).collect()
}
