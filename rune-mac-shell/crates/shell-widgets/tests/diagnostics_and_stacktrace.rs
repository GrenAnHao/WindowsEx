use std::collections::BTreeMap;
use std::sync::Arc;

use shell_widget_ir::{TrapKind, WidgetSize};
use shell_widgets::{
    HostLogBuffer, HostTelemetrySnapshot, SandboxEvalRequest, SwrNetService, WidgetKvStore,
    compile_widget_source, eval_widget_sandboxed,
};

#[test]
fn compile_diagnostics_capture_exact_line_col_and_snippet() {
    let broken = "pub fn manifest() { #{ id: \"x\", name: \"X\", sizes: [\"small\"] } }\npub fn render(ctx) {\n    let a = ;\n}\n";
    let err_list = compile_widget_source("broken.rn", "broken", broken, true, None)
        .err()
        .expect("broken script must fail compilation");
    assert!(!err_list.is_empty());
    let first = &err_list[0];
    assert_eq!(first.file, "broken.rn");
    assert_eq!(first.line, 3);
    assert!(first.col >= 1);
    assert!(first.snippet_lines.iter().any(|(ln, txt)| *ln == 3 && txt.contains("let a = ;")));
}

#[test]
fn runtime_trap_collects_stackframes_and_capture_io_only_in_dev_mode() {
    let trap_src = r#"
        pub fn manifest() { #{ id: "trap", name: "Trap", sizes: ["small"], permissions: ["sys.metrics"] } }
        fn inner_fault() {
            println!("debug stdout before fault");
            ::host::log::info("checkpoint inside inner_fault");
            let x = 1 / 0;
            x
        }
        pub fn render(ctx) {
            let v = inner_fault();
            ui::tree(ui::glass_bg(), 60, 0.5, ui::text("t", `${v}`, "body", 12.0, "primary"))
        }
    "#;

    // 1. Dev Mode ON: debug_info + stack frames + capture_io + ::host::log
    let dev_logs = HostLogBuffer::new(true);
    let compiled_dev = compile_widget_source("trap.rn", "trap", trap_src, true, Some(&dev_logs))
        .expect("compiles cleanly");
    assert!(compiled_dev.debug_info_enabled);

    let res_dev = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &compiled_dev,
        instance_id: 1,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::new(HostTelemetrySnapshot::default()),
        settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::new(WidgetKvStore::in_memory()),
        net_service: Arc::new(SwrNetService::new_headless()),
        logs: dev_logs.clone(),
        action_slot: None,
    });
    let trap = res_dev.trap.expect("divide by zero must trap");
    assert_eq!(trap.kind, TrapKind::RuntimeError);
    assert!(!trap.frames.is_empty(), "expected runtime stack frames in Dev Mode");
    assert_eq!(trap.frames[0].file, "trap.rn");
    assert!(trap.frames[0].line >= 5);

    let captured = dev_logs.snapshot();
    assert!(captured.iter().any(|e| e.source == "stdout" && e.message.contains("debug stdout")));
    assert!(captured.iter().any(|e| e.source == "script" && e.message.contains("inner_fault")));

    // 2. Production Mode (Dev Mode OFF): zero debug_info, zero capture_io, zero logs collected
    let prod_logs = HostLogBuffer::new(false);
    let compiled_prod = compile_widget_source("trap.rn", "trap", trap_src, false, Some(&prod_logs))
        .expect("compiles cleanly in prod too");
    assert!(!compiled_prod.debug_info_enabled);
    assert!(compiled_prod.capture_io.is_none());

    let res_prod = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &compiled_prod,
        instance_id: 2,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: false,
        stress_once: None,
        telemetry: Arc::new(HostTelemetrySnapshot::default()),
        settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::new(WidgetKvStore::in_memory()),
        net_service: Arc::new(SwrNetService::new_headless()),
        logs: prod_logs.clone(),
        action_slot: None,
    });
    assert!(res_prod.trap.is_some());
    assert!(prod_logs.snapshot().is_empty());
}
