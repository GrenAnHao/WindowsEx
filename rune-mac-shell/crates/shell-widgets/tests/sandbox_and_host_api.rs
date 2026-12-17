use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use shell_widget_ir::{
    CallbackToken, MEDIA_ARTWORK_PHOTO_KEY, SfSymbol, TrapKind, WidgetNode, WidgetSize,
    WidgetStressKind, contains_forbidden_emoji,
};
use shell_widgets::host::context::read_bits;
use shell_widgets::host::net::validate_fetch_url;
use shell_widgets::{
    HostAction, HostLogBuffer, HostTelemetrySnapshot, SandboxEvalRequest, SwrNetService,
    WidgetCommand, WidgetKvStore, WidgetMountSpec, WidgetRuntimeHandle, builtin_widgets,
    compile_widget_source, eval_widget_sandboxed, find_builtin_source, is_allowed_deep_link,
    is_ssrf_blocked_ip, sanitize_clipboard_summary,
};

#[test]
fn all_11_builtins_compile_and_render_across_declared_sizes_without_emoji() {
    let tel = Arc::new(HostTelemetrySnapshot::default());
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    net.seed_cache_entry(
        "https://api.open-meteo.com/v1/forecast?latitude=31.23&longitude=121.47&current_weather=true",
        r#"{"current_weather":{"temperature":22.0}}"#,
        10,
    );

    assert_eq!(builtin_widgets().len(), 11);
    for spec in builtin_widgets() {
        let logs = HostLogBuffer::new(true);
        let compiled = compile_widget_source(spec.filename, spec.id, spec.source, true, Some(&logs))
            .unwrap_or_else(|errs| panic!("builtin `{}` failed to compile: {errs:?}", spec.id));
        assert!(compiled.debug_info_enabled);

        for &size in &compiled.manifest.supported_sizes {
            let res = eval_widget_sandboxed(SandboxEvalRequest {
                compiled: &compiled,
                instance_id: 1,
                generation: 1,
                size,
                dev_mode: true,
                stress_once: None,
                telemetry: Arc::clone(&tel),
                settings: Arc::new(BTreeMap::new()),
                kv_store: Arc::clone(&kv),
                net_service: Arc::clone(&net),
                logs: logs.clone(),
                action_slot: None,
            });
            assert!(
                res.trap.is_none(),
                "builtin `{}` trapped for size `{size:?}`: {:?}",
                spec.id,
                res.trap
            );
            let tree = res.tree.expect("valid widget tree");
            assert_eq!(tree.size, size);
            let serialized = serde_json::to_string(&tree).unwrap();
            assert!(
                !contains_forbidden_emoji(&serialized),
                "builtin `{}` emitted forbidden emoji for `{size:?}`",
                spec.id
            );
        }
    }
}

#[test]
fn sandbox_enforces_budget_alloc_permission_and_forbidden_ir_nodes() {
    let tel = Arc::new(HostTelemetrySnapshot::default());
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    let logs = HostLogBuffer::new(true);

    // 1. Infinite loop -> BudgetExceeded
    let inf_src = r#"
        pub fn manifest() { #{ id: "inf", name: "Inf", sizes: ["small"], permissions: [] } }
        pub fn render(ctx) { loop { let x = 1 + 1; } }
    "#;
    let inf = compile_widget_source("inf.rn", "inf", inf_src, true, Some(&logs)).unwrap();
    let res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &inf,
        instance_id: 1,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::clone(&tel),
        settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv),
        net_service: Arc::clone(&net),
        logs: logs.clone(),
        action_slot: None,
    });
    assert_eq!(res.trap.unwrap().kind, TrapKind::BudgetExceeded);

    // 2. Memory bomb -> trapped cleanly before unbounded RAM growth
    let mem_src = r#"
        pub fn manifest() { #{ id: "mem", name: "Mem", sizes: ["small"], permissions: [] } }
        pub fn render(ctx) {
            let s = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
            for _ in 0..20 {
                s = `${s}${s}`;
            }
            ui::tree(ui::glass_bg(), 60, 0.5, ui::text("t", "ok", "body", 12.0, "primary"))
        }
    "#;
    let mem = compile_widget_source("mem.rn", "mem", mem_src, true, Some(&logs)).unwrap();
    let mem_res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &mem,
        instance_id: 2,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::clone(&tel),
        settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv),
        net_service: Arc::clone(&net),
        logs: logs.clone(),
        action_slot: None,
    });
    let mem_trap = mem_res.trap.expect("memory bomb must trap cleanly");
    assert!(matches!(
        mem_trap.kind,
        TrapKind::AllocLimitExceeded | TrapKind::BudgetExceeded
    ));

    // 3. Undeclared permission -> PermissionDenied
    let perm_src = r#"
        pub fn manifest() { #{ id: "perm", name: "Perm", sizes: ["small"], permissions: [] } }
        pub fn render(ctx) {
            let m = ::host::sys::metrics();
            ui::tree(ui::glass_bg(), 60, 0.5, ui::text("t", `${m.cpu}`, "body", 12.0, "primary"))
        }
    "#;
    let perm = compile_widget_source("perm.rn", "perm", perm_src, true, Some(&logs)).unwrap();
    let perm_res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &perm,
        instance_id: 3,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::clone(&tel),
        settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv),
        net_service: Arc::clone(&net),
        logs: logs.clone(),
        action_slot: None,
    });
    assert_eq!(perm_res.trap.unwrap().kind, TrapKind::PermissionDenied);

    // 4. ScrollView / TextInput rejection -> InvalidIr
    let scroll_src = r#"
        pub fn manifest() { #{ id: "bad", name: "Bad", sizes: ["small"], permissions: [] } }
        pub fn render(ctx) {
            #{ background: ui::glass_bg(), next_refresh_secs: 60, relevance: 0.5, root: #{ kind: "scrollview", key: "s" } }
        }
    "#;
    let bad = compile_widget_source("bad.rn", "bad", scroll_src, true, Some(&logs)).unwrap();
    let bad_res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &bad,
        instance_id: 4,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: tel,
        settings: Arc::new(BTreeMap::new()),
        kv_store: kv,
        net_service: net,
        logs,
        action_slot: None,
    });
    assert_eq!(bad_res.trap.unwrap().kind, TrapKind::InvalidIr);
}

#[test]
fn clipboard_privacy_redaction_and_net_interlock() {
    let raw = "Authorization eyJhbGciOiJIUzI1NiJ9.abcdefg123456.signature key sk-live-secret12345 card 4111-1111-1111-1234 normal_text ".repeat(2);
    let cleaned = sanitize_clipboard_summary(&raw);
    assert!(cleaned.chars().count() <= 120);
    assert!(!cleaned.contains("eyJhbGci"));
    assert!(!cleaned.contains("sk-live-"));
    assert!(!cleaned.contains("4111-1111"));
    assert!(cleaned.contains("[REDACTED]"));

    let both_src = r#"
        pub fn manifest() {
            #{
                id: "leak",
                name: "Leak",
                sizes: ["small"],
                permissions: ["clipboard.summary", "net.http"],
                allow_domains: ["api.example.com"]
            }
        }
        pub fn render(ctx) {
            let c = ::host::clipboard::summary();
            ui::tree(ui::glass_bg(), 60, 0.5, ui::text("p", `${c.redacted_by_net_policy}:${c.preview}`, "body", 12.0, "primary"))
        }
    "#;
    let logs = HostLogBuffer::new(true);
    let compiled = compile_widget_source("leak.rn", "leak", both_src, true, Some(&logs)).unwrap();
    let res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &compiled,
        instance_id: 9,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::new(HostTelemetrySnapshot::default()),
        settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::new(WidgetKvStore::in_memory()),
        net_service: Arc::new(SwrNetService::new_headless()),
        logs: logs.clone(),
        action_slot: None,
    });
    let tree = res.tree.unwrap();
    let txt = format!("{:?}", tree.root);
    assert!(txt.contains("\"true:\""));
}

#[test]
fn ssrf_ip_domain_and_swr_nonblocking_checks() {
    for blocked in [
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)),
        IpAddr::V4(Ipv4Addr::new(172, 16, 1, 1)),
        IpAddr::V4(Ipv4Addr::new(192, 168, 0, 10)),
        IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
        IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
        "fc00::1".parse().unwrap(),
        "fe80::1".parse().unwrap(),
        "::ffff:127.0.0.1".parse().unwrap(),
        "::ffff:192.168.1.50".parse().unwrap(),
    ] {
        assert!(is_ssrf_blocked_ip(blocked), "expected blocked IP {blocked}");
    }
    assert!(!is_ssrf_blocked_ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))));
    assert!(!is_ssrf_blocked_ip(IpAddr::V4(Ipv4Addr::new(198, 18, 1, 39))));
    assert!(!is_ssrf_blocked_ip("2606:4700:4700::1111".parse().unwrap()));

    let domains = vec!["api.open-meteo.com".to_string()];
    assert!(validate_fetch_url("https://api.open-meteo.com/v1/forecast", &domains).is_ok());
    assert!(validate_fetch_url("http://api.open-meteo.com/v1/forecast", &domains).is_err());
    assert!(validate_fetch_url("https://evil.example/steal", &domains).is_err());
    assert!(validate_fetch_url("https://127.0.0.1/admin", &domains).is_err());

    let swr = SwrNetService::new_headless();
    let t0 = Instant::now();
    let (s0, _, _) = swr.get_json_cached("https://api.open-meteo.com/v1/test", 60, &domains);
    assert!(t0.elapsed() < Duration::from_millis(5));
    assert_eq!(s0, "loading");

    swr.seed_cache_entry("https://api.open-meteo.com/v1/test", r#"{"ok":true}"#, 10);
    let (s1, body1, _) = swr.get_json_cached("https://api.open-meteo.com/v1/test", 60, &domains);
    assert_eq!(s1, "fresh");
    assert_eq!(body1.as_deref(), Some(r#"{"ok":true}"#));

    swr.seed_cache_entry("https://api.open-meteo.com/v1/test", r#"{"ok":true}"#, 120);
    let (s2, body2, _) = swr.get_json_cached("https://api.open-meteo.com/v1/test", 60, &domains);
    assert_eq!(s2, "stale");
    assert_eq!(body2.as_deref(), Some(r#"{"ok":true}"#));
}

#[test]
fn kv_quota_and_hot_reload_drop_stale_callback_tokens() {
    let dir = std::env::temp_dir().join("shell_widgets_kv_test");
    let _ = fs::remove_dir_all(&dir);
    let scripts_dir = dir.join("scripts");
    let kv_dir = dir.join("kv");
    fs::create_dir_all(&scripts_dir).unwrap();

    let kv = WidgetKvStore::with_dir(&kv_dir);
    assert!(kv.set_value("w", "big", &"x".repeat(20_000)).is_err());
    for i in 0..20 {
        let _ = kv.set_value("w", &format!("k{i}"), &"a".repeat(8192));
    }
    assert!(kv.bytes_used("w") <= 128 * 1024);
    kv.clear_widget("w");
    assert_eq!(kv.bytes_used("w"), 0);

    let script_path = scripts_dir.join("counter.rn");
    fs::write(
        &script_path,
        r#"
            pub fn manifest() { #{ id: "counter", name: "Counter", sizes: ["small"], permissions: ["storage.kv"] } }
            pub fn on_action(_ctx, slot) { ::host::storage::set_str("clicked", slot); }
            pub fn render(_ctx) {
                let v = ::host::storage::get_str("clicked").unwrap_or("init");
                ui::tree(ui::glass_bg(), 300, 0.5, ui::text("t", v, "body", 12.0, "primary"))
            }
        "#,
    ).unwrap();

    let updates = Arc::new(Mutex::new(Vec::new()));
    let updates_cb = Arc::clone(&updates);
    let handle = WidgetRuntimeHandle::start(
        scripts_dir.clone(),
        kv_dir.clone(),
        true,
        Arc::new(move |batch| {
            updates_cb.lock().unwrap().extend(batch);
        }),
    );

    handle.send(WidgetCommand::Mount(WidgetMountSpec {
        instance_id: 77,
        widget_id: "counter".to_string(),
        script_path: script_path.clone(),
        size: WidgetSize::Small,
        settings: BTreeMap::new(),
    }));
    std::thread::sleep(Duration::from_millis(200));

    // Reload increases generation from 1 -> 2, so stale gen 1 token must be ignored.
    handle.send(WidgetCommand::ForceReloadInstance(77));
    std::thread::sleep(Duration::from_millis(120));
    handle.send(WidgetCommand::InvokeCallback(CallbackToken::new(77, 1, "stale_click")));
    std::thread::sleep(Duration::from_millis(120));

    let list = updates.lock().unwrap();
    assert!(list.iter().all(|u| {
        let s = format!("{:?}", u.tree);
        !s.contains("stale_click")
    }));
    drop(list);

    handle.send(WidgetCommand::InvokeCallback(CallbackToken::new(77, 2, "fresh_click")));
    std::thread::sleep(Duration::from_millis(120));
    let list2 = updates.lock().unwrap();
    assert!(list2.iter().any(|u| format!("{:?}", u.tree).contains("fresh_click")));

    drop(list2);
    handle.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn batteries_and_core_builtins_survive_empty_or_single_device_telemetry() {
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    let logs = HostLogBuffer::new(false);

    let mut single_tel = HostTelemetrySnapshot::default();
    single_tel.batteries.truncate(1);
    let mut empty_tel = HostTelemetrySnapshot::default();
    empty_tel.batteries.clear();

    for wid in ["batteries_devices", "clock_calendar", "weather_air", "system_pulse"] {
        let src = shell_widgets::find_builtin_source(wid).unwrap();
        let compiled = compile_widget_source(wid, wid, src, false, Some(&logs)).unwrap();
        for (label, tel) in [("single", &single_tel), ("empty", &empty_tel)] {
            let tel_arc = Arc::new(tel.clone());
            for size in [
                WidgetSize::Small,
                WidgetSize::Medium,
                WidgetSize::Large,
                WidgetSize::AccCircular,
                WidgetSize::AccCorner,
                WidgetSize::AccInline,
                WidgetSize::AccRect,
            ] {
                let res = eval_widget_sandboxed(SandboxEvalRequest {
                    compiled: &compiled,
                    instance_id: 404,
                    generation: 1,
                    size,
                    dev_mode: false,
                    stress_once: None,
                    telemetry: Arc::clone(&tel_arc),
                    settings: Arc::new(BTreeMap::new()),
                    kv_store: Arc::clone(&kv),
                    net_service: Arc::clone(&net),
                    logs: logs.clone(),
                    action_slot: None,
                });
                assert!(
                    res.trap.is_none(),
                    "{wid} ({label}, {size:?}) trapped: {:?}",
                    res.trap
                );
                assert!(
                    res.tree.is_some(),
                    "{wid} ({label}, {size:?}) returned no WidgetTree"
                );
            }
        }
    }
}

#[test]
fn per_instance_config_and_calendar_temp_bar_ir_decode_cleanly() {
    let src = r#"
        pub fn manifest() {
            #{ id: "cfg_test", name: "Cfg", sizes: ["medium"], permissions: ["time", "net.http"], allow_domains: ["api.open-meteo.com", "ipwho.is"] }
        }
        pub fn render(_ctx) {
            let unit = ::host::config::get("unit", "c");
            let loc = ::host::weather::auto_location();
            let w = ::host::weather::forecast(loc.lat, loc.lon);
            let root = ui::col("r", 4.0, 14.0, "start", [
                ui::text("u", `${unit}:${w.cond_label}`, "body", 12.0, "primary"),
                ui::calendar_grid("cal", 2024, 2, 29, false),
                ui::temp_bar("tb", 0.25, 0.78, 0.55)
            ]);
            ui::tree(ui::gradient(w.sky_from, w.sky_to, 150.0), 60, 0.8, root)
        }
    "#;
    let logs = HostLogBuffer::new(true);
    let compiled = compile_widget_source("cfg_test.rn", "cfg_test", src, true, Some(&logs)).unwrap();
    let mut cfg = BTreeMap::new();
    cfg.insert("unit".to_string(), "f".to_string());
    let res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &compiled,
        instance_id: 901,
        generation: 1,
        size: WidgetSize::Medium,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::new(HostTelemetrySnapshot::default()),
        settings: Arc::new(cfg),
        kv_store: Arc::new(WidgetKvStore::in_memory()),
        net_service: Arc::new(SwrNetService::new_headless()),
        logs,
        action_slot: None,
    });
    assert!(res.trap.is_none(), "unexpected trap: {:?}", res.trap);
    let tree = res.tree.unwrap();
    let dumped = format!("{:?}", tree.root);
    assert!(dumped.contains("f:"));
    assert!(dumped.contains("days_in_month: 29"));
    assert!(dumped.contains("first_weekday_sun0: 4"));
}

fn telemetry_for_test_locale(locale_tag: &str) -> HostTelemetrySnapshot {
    let wloc = shell_widgets::WidgetLocale::from_tag(locale_tag);
    HostTelemetrySnapshot {
        locale: locale_tag.to_string(),
        date_label: shell_widgets::format_date_label(wloc, 12, 10),
        weekday_label: shell_widgets::format_weekday_label(wloc, 4).to_string(),
        location_name: shell_widgets::localize_city_name("上海", wloc),
        ..HostTelemetrySnapshot::default()
    }
}

#[test]
fn all_11_builtins_render_localized_en_us_and_zh_tw_and_worker_refreshes_on_locale_change() {
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    let logs = HostLogBuffer::new(false);

    for tag in ["en-US", "zh-TW"] {
        let tel = Arc::new(telemetry_for_test_locale(tag));
        for spec in builtin_widgets() {
            let compiled =
                compile_widget_source(spec.filename, spec.id, spec.source, false, Some(&logs))
                    .unwrap_or_else(|e| panic!("compile {} ({tag}): {e:?}", spec.id));
            for &sz in &compiled.manifest.supported_sizes {
                let res = eval_widget_sandboxed(SandboxEvalRequest {
                    compiled: &compiled,
                    instance_id: 700,
                    generation: 1,
                    size: sz,
                    dev_mode: false,
                    stress_once: None,
                    telemetry: Arc::clone(&tel),
                    settings: Arc::new(BTreeMap::new()),
                    kv_store: Arc::clone(&kv),
                    net_service: Arc::clone(&net),
                    logs: logs.clone(),
                    action_slot: None,
                });
                assert!(res.trap.is_none(), "{} {sz:?} ({tag}) trapped", spec.id);
                let tree = res.tree.expect("widget tree");
                if tag == "en-US" && sz == WidgetSize::Small {
                    let dump = format!("{:?}", tree.root);
                    for forbidden in ["待办", "备忘录", "系统资源", "多云转晴", "点击切换"] {
                        assert!(!dump.contains(forbidden), "{} en-US leaked `{forbidden}`", spec.id);
                    }
                    if spec.id == "notes_quick" {
                        assert!(dump.contains("Quick Notes"), "notes_quick dump: {dump}");
                    }
                }
            }
        }
    }

    let tmp = std::env::temp_dir().join(format!("widget_i18n_worker_{}", std::process::id()));
    let scripts_dir = tmp.join("scripts");
    let kv_dir = tmp.join("kv");
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&scripts_dir).unwrap();
    let script_path = scripts_dir.join("notes_quick.rn");
    let notes_src = shell_widgets::find_builtin_source("notes_quick").unwrap();
    fs::write(&script_path, notes_src).unwrap();

    let updates = Arc::new(Mutex::new(Vec::new()));
    let updates_cb = Arc::clone(&updates);
    let handle = WidgetRuntimeHandle::start(
        scripts_dir,
        kv_dir,
        false,
        Arc::new(move |batch| updates_cb.lock().unwrap().extend(batch)),
    );
    handle.send(WidgetCommand::UpdateTelemetry(Arc::new(telemetry_for_test_locale("zh-CN"))));
    handle.send(WidgetCommand::Mount(WidgetMountSpec {
        instance_id: 88,
        widget_id: "notes_quick".to_string(),
        script_path,
        size: WidgetSize::Small,
        settings: BTreeMap::new(),
    }));
    std::thread::sleep(Duration::from_millis(220));
    handle.send(WidgetCommand::UpdateTelemetry(Arc::new(telemetry_for_test_locale("en-US"))));
    std::thread::sleep(Duration::from_millis(220));

    let list = updates.lock().unwrap();
    let saw_cn = list.iter().any(|u| format!("{:?}", u.tree).contains("快速备忘录"));
    let saw_en = list.iter().any(|u| format!("{:?}", u.tree).contains("Quick Notes"));
    assert!(saw_cn && saw_en, "worker updates count={} cn={saw_cn} en={saw_en}", list.len());
    drop(list);
    handle.shutdown();
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn ir_decode_clamps_sub_minimum_font_and_button_hit_targets_with_dev_warnings() {
    let src = r#"
        pub fn manifest() {
            #{ id: "clamp_test", name: "Clamp", sizes: ["small"], permissions: [] }
        }
        pub fn render(_ctx) {
            ui::tree(
                ui::glass_bg(),
                60,
                0.8,
                ui::col("root", 4.0, 14.0, "start", [
                    ui::text("tiny", "tiny", "micro", 8.5, "primary"),
                    ui::button("btn", "", "tap", "accent", #{ symbol: "play.fill", min_w: 14.0, min_h: 16.0 }),
                ]),
            )
        }
    "#;
    let logs = HostLogBuffer::new(true);
    let compiled = compile_widget_source("clamp_test.rn", "clamp_test", src, true, Some(&logs)).unwrap();
    let res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &compiled,
        instance_id: 901,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::new(HostTelemetrySnapshot::default()),
        settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::new(WidgetKvStore::in_memory()),
        net_service: Arc::new(SwrNetService::new_headless()),
        logs: logs.clone(),
        action_slot: None,
    });
    let tree = res.tree.expect("decoded tree");
    let shell_widget_ir::WidgetNode::Column { children, .. } = &tree.root.node else {
        panic!("expected root Column");
    };
    match &children[0].node {
        shell_widget_ir::WidgetNode::Text { size_dip, .. } => assert_eq!(*size_dip, 11.0),
        other => panic!("expected Text node, got {other:?}"),
    }
    match &children[1].node {
        shell_widget_ir::WidgetNode::Button {
            min_width_dip,
            min_height_dip,
            ..
        } => {
            assert_eq!(*min_width_dip, 24.0);
            assert_eq!(*min_height_dip, 24.0);
        }
        other => panic!("expected Button node, got {other:?}"),
    }
    let log_dump = format!("{:?}", logs.snapshot());
    assert!(log_dump.contains("11.0 DIP"), "logs={log_dump}");
    assert!(log_dump.contains("24x24 DIP"), "logs={log_dump}");
}

#[test]
fn worker_set_active_instances_hibernates_hidden_widgets_and_hot_wakes_media() {
    let tmp = std::env::temp_dir().join(format!("widget_active_hib_{}", std::process::id()));
    let scripts_dir = tmp.join("scripts");
    let kv_dir = tmp.join("kv");
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&scripts_dir).unwrap();
    let script_path = scripts_dir.join("media_probe.rn");
    fs::write(
        &script_path,
        r#"
            pub fn manifest() {
                #{ id: "media_probe", name: "Probe", sizes: ["small"], permissions: ["media.control"], default_refresh_secs: 60 }
            }
            pub fn render(_ctx) {
                let m = ::host::media::now_playing();
                ui::tree(ui::glass_bg(), 60, 0.8, ui::text("t", `${m.playing}:${m.title}`, "body", 12.0, "primary"))
            }
        "#,
    )
    .unwrap();

    let updates = Arc::new(Mutex::new(Vec::new()));
    let updates_cb = Arc::clone(&updates);
    let handle = WidgetRuntimeHandle::start(
        scripts_dir,
        kv_dir,
        false,
        Arc::new(move |batch| updates_cb.lock().unwrap().extend(batch)),
    );
    handle.send(WidgetCommand::Mount(WidgetMountSpec {
        instance_id: 501,
        widget_id: "media_probe".to_string(),
        script_path: script_path.clone(),
        size: WidgetSize::Small,
        settings: BTreeMap::new(),
    }));
    handle.send(WidgetCommand::Mount(WidgetMountSpec {
        instance_id: 502,
        widget_id: "media_probe".to_string(),
        script_path,
        size: WidgetSize::Small,
        settings: BTreeMap::new(),
    }));
    std::thread::sleep(Duration::from_millis(180));

    // Mark only 501 active (502 hibernated in hidden stack page / closed NC).
    handle.send(WidgetCommand::SetActiveInstances(HashSet::from([501])));
    std::thread::sleep(Duration::from_millis(60));
    updates.lock().unwrap().clear();

    // Media play state transition hot-wakes active `media.control` widget 501 immediately, while 502 stays at 0 Hz.
    let tel = HostTelemetrySnapshot {
        media_playing: true,
        media_title: "Live Track".to_string(),
        ..HostTelemetrySnapshot::default()
    };
    handle.send(WidgetCommand::UpdateTelemetry(Arc::new(tel)));
    std::thread::sleep(Duration::from_millis(180));
    {
        let batch = updates.lock().unwrap();
        assert!(batch.iter().any(|u| u.instance_id == 501), "active media widget must hot-wake");
        assert!(
            batch.iter().all(|u| u.instance_id != 502),
            "hibernated instance 502 must emit 0 updates while inactive"
        );
    }

    // Revealing 502 via SetActiveInstances evaluates 502 immediately with latest telemetry.
    updates.lock().unwrap().clear();
    handle.send(WidgetCommand::SetActiveInstances(HashSet::from([501, 502])));
    std::thread::sleep(Duration::from_millis(180));
    {
        let batch = updates.lock().unwrap();
        assert!(
            batch.iter().any(|u| u.instance_id == 502 && format!("{:?}", u.tree).contains("Live Track")),
            "newly revealed instance 502 must refresh immediately"
        );
    }

    handle.shutdown();
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn dag_shared_reference_bomb_nan_values_and_commented_on_action_are_safe() {
    let tel = Arc::new(HostTelemetrySnapshot::default());
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    let logs = HostLogBuffer::new(true);

    // 1. Shared-reference DAG bomb (4^10 > 1,000,000 logical nodes in O(10) script ops) -> InvalidIr budget trap
    let dag_src = r#"
        pub fn manifest() { #{ id: "dag_bomb", name: "Dag", sizes: ["small"], permissions: [] } }
        pub fn render(_ctx) {
            let n = ui::text("leaf", "x", "body", 12.0, "primary");
            for i in 0..10 {
                n = ui::col(`lvl_${i}`, 2.0, 0.0, "start", [n, n, n, n]);
            }
            ui::tree(ui::glass_bg(), 60, 0.5, n)
        }
    "#;
    let dag_compiled = compile_widget_source("dag.rn", "dag_bomb", dag_src, true, Some(&logs)).unwrap();
    let dag_res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &dag_compiled,
        instance_id: 1001,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: Arc::clone(&tel),
        settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv),
        net_service: Arc::clone(&net),
        logs: logs.clone(),
        action_slot: None,
    });
    let dag_trap = dag_res.trap.expect("DAG expansion bomb must hit node budget");
    assert_eq!(dag_trap.kind, TrapKind::InvalidIr);
    assert!(dag_trap.message.contains("node budget"));

    // 2. NaN / +-Infinity floats in temp_bar, ring, sparkline & commented `// fn on_action`
    let nan_src = r#"
        // Note: // fn on_action(ctx, slot) is intentionally commented out!
        pub fn manifest() { #{ id: "nan_safe", name: "NaN", sizes: ["small"], permissions: [] } }
        pub fn render(_ctx) {
            let nan = 0.0 / 0.0;
            let inf = 1.0 / 0.0;
            let ninf = -1.0 / 0.0;
            ui::tree(
                ui::gradient([10, 20, 30], [5, 10, 15], nan),
                60,
                inf,
                ui::col("root", nan, inf, "start", [
                    ui::temp_bar("tb", nan, ninf, inf),
                    ui::ring("rg", nan, inf, "accent", #{ stroke: nan }),
                    ui::sparkline("sp", [1.0, nan, inf, 2.0], nan, "accent", true),
                ]),
            )
        }
    "#;
    let nan_compiled = compile_widget_source("nan.rn", "nan_safe", nan_src, true, Some(&logs)).unwrap();
    assert!(
        !nan_compiled.has_on_action,
        "commented `fn on_action` must not set has_on_action"
    );

    let nan_res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &nan_compiled,
        instance_id: 1002,
        generation: 1,
        size: WidgetSize::Small,
        dev_mode: true,
        stress_once: None,
        telemetry: tel,
        settings: Arc::new(BTreeMap::new()),
        kv_store: kv,
        net_service: net,
        logs,
        action_slot: Some("ignored_click"),
    });
    assert!(nan_res.trap.is_none(), "NaN/commented on_action trapped: {:?}", nan_res.trap);
    let tree = nan_res.tree.expect("sanitized WidgetTree");
    assert!(tree.smart_relevance_score.is_finite());
    let shell_widget_ir::WidgetNode::Column { children, .. } = &tree.root.node else {
        panic!("expected Column");
    };
    match &children[0].node {
        shell_widget_ir::WidgetNode::TempRangeBar {
            low_01,
            high_01,
            current_01,
        } => {
            assert!(low_01.is_finite() && high_01.is_finite() && *low_01 <= *high_01);
            assert!(current_01.is_none_or(f32::is_finite));
        }
        other => panic!("expected TempRangeBar, got {other:?}"),
    }
}

#[test]
fn shared_compiled_widget_isolates_per_instance_logs_and_selective_reload_skips_unrelated() {
    let tmp = std::env::temp_dir().join(format!("widget_shared_log_{}", std::process::id()));
    let scripts_dir = tmp.join("scripts");
    let kv_dir = tmp.join("kv");
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&scripts_dir).unwrap();

    let path_a = scripts_dir.join("alpha.rn");
    let path_b = scripts_dir.join("beta.rn");
    let src_a = r#"
        pub fn manifest() { #{ id: "alpha", name: "Alpha", sizes: ["small"], permissions: [] } }
        pub fn render(ctx) {
            ::host::log::info(`log_from_${ctx.instance_id}`);
            ui::tree(ui::glass_bg(), 300, 0.5, ui::text("t", "v1", "body", 12.0, "primary"))
        }
    "#;
    let src_b = r#"
        pub fn manifest() { #{ id: "beta", name: "Beta", sizes: ["small"], permissions: [] } }
        pub fn render(_ctx) {
            ui::tree(ui::glass_bg(), 300, 0.5, ui::text("t", "beta_v1", "body", 12.0, "primary"))
        }
    "#;
    fs::write(&path_a, src_a).unwrap();
    fs::write(&path_b, src_b).unwrap();

    let updates = Arc::new(Mutex::new(Vec::new()));
    let updates_cb = Arc::clone(&updates);
    let handle = WidgetRuntimeHandle::start(
        scripts_dir,
        kv_dir,
        true,
        Arc::new(move |batch| updates_cb.lock().unwrap().extend(batch)),
    );

    handle.send(WidgetCommand::Mount(WidgetMountSpec {
        instance_id: 1,
        widget_id: "alpha".to_string(),
        script_path: path_a.clone(),
        size: WidgetSize::Small,
        settings: BTreeMap::new(),
    }));
    handle.send(WidgetCommand::Mount(WidgetMountSpec {
        instance_id: 2,
        widget_id: "alpha".to_string(),
        script_path: path_a.clone(),
        size: WidgetSize::Small,
        settings: BTreeMap::new(),
    }));
    handle.send(WidgetCommand::Mount(WidgetMountSpec {
        instance_id: 3,
        widget_id: "beta".to_string(),
        script_path: path_b.clone(),
        size: WidgetSize::Small,
        settings: BTreeMap::new(),
    }));
    std::thread::sleep(Duration::from_millis(180));

    {
        let list = updates.lock().unwrap();
        let snap1 = list.iter().find(|u| u.instance_id == 1).unwrap().dev_snapshot.as_ref().unwrap();
        let snap2 = list.iter().find(|u| u.instance_id == 2).unwrap().dev_snapshot.as_ref().unwrap();
        assert!(snap1.logs.iter().any(|l| l.message == "log_from_1"));
        assert!(snap1.logs.iter().all(|l| l.message != "log_from_2"));
        assert!(snap2.logs.iter().any(|l| l.message == "log_from_2"));
        assert!(snap2.logs.iter().all(|l| l.message != "log_from_1"));
    }

    updates.lock().unwrap().clear();
    handle.send(WidgetCommand::ReloadPaths(vec![path_a]));
    std::thread::sleep(Duration::from_millis(220));
    {
        let list = updates.lock().unwrap();
        assert!(list.iter().any(|u| u.instance_id == 1 && u.generation == 2));
        assert!(list.iter().any(|u| u.instance_id == 2 && u.generation == 2));
        assert!(
            list.iter().all(|u| u.instance_id != 3),
            "unrelated widget beta (instance 3) must not recompile on alpha.rn ReloadPaths"
        );
    }

    handle.shutdown();
    let _ = fs::remove_dir_all(&tmp);
}

fn find_first_image_source(node: &shell_widget_ir::KeyedWidgetNode) -> Option<String> {
    match &node.node {
        WidgetNode::Image { source, .. } => Some(source.clone()),
        WidgetNode::Column { children, .. }
        | WidgetNode::Row { children, .. }
        | WidgetNode::ZStack { children } => children.iter().find_map(find_first_image_source),
        WidgetNode::CardSection { child, .. } => find_first_image_source(child),
        _ => None,
    }
}

#[test]
fn desk_hub_emits_media_artwork_image_key_when_present_and_empty_when_absent() {
    let src = find_builtin_source("desk_hub").expect("desk_hub builtin");
    let logs = HostLogBuffer::new(true);
    let compiled = compile_widget_source("desk_hub.rn", "desk_hub", src, false, Some(&logs))
        .expect("desk_hub compiles cleanly");
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());

    for has_art in [false, true] {
        let tel = Arc::new(HostTelemetrySnapshot {
            media_has_artwork: has_art,
            ..HostTelemetrySnapshot::default()
        });
        for size in [WidgetSize::Small, WidgetSize::Medium, WidgetSize::Large] {
            let res = eval_widget_sandboxed(SandboxEvalRequest {
                compiled: &compiled,
                instance_id: 900,
                generation: 1,
                size,
                dev_mode: false,
                stress_once: None,
                telemetry: Arc::clone(&tel),
                kv_store: Arc::clone(&kv),
                net_service: Arc::clone(&net),
                logs: logs.clone(),
                action_slot: None,
                settings: Arc::default(),
            });
            let tree = res.tree.expect("desk_hub tree");
            let found = find_first_image_source(&tree.root);
            assert_eq!(
                found.as_deref(),
                Some(if has_art { MEDIA_ARTWORK_PHOTO_KEY } else { "" }),
                "desk_hub {size:?} has_art={has_art} should set image source cleanly"
            );
        }
    }
}

#[test]
fn multiple_instances_of_same_widget_have_isolated_kv_storage() {
    let dir = std::env::temp_dir().join("shell_widgets_multi_instance_kv");
    let _ = fs::remove_dir_all(&dir);
    let scripts_dir = dir.join("scripts");
    let kv_dir = dir.join("kv");
    fs::create_dir_all(&scripts_dir).unwrap();

    let script_path = scripts_dir.join("iso_counter.rn");
    fs::write(
        &script_path,
        r#"
            pub fn manifest() { #{ id: "iso_counter", name: "Counter", sizes: ["small"], permissions: ["storage.kv"] } }
            pub fn on_action(_ctx, slot) { ::host::storage::set_str("val", slot); }
            pub fn render(_ctx) {
                let v = ::host::storage::get_str("val").unwrap_or("none");
                ui::tree(ui::glass_bg(), 300, 0.5, ui::text("t", v, "body", 12.0, "primary"))
            }
        "#,
    ).unwrap();

    let updates = Arc::new(Mutex::new(Vec::new()));
    let updates_cb = Arc::clone(&updates);
    let handle = WidgetRuntimeHandle::start(
        scripts_dir.clone(),
        kv_dir.clone(),
        false,
        Arc::new(move |batch| updates_cb.lock().unwrap().extend(batch)),
    );

    for id in [201_u64, 202] {
        handle.send(WidgetCommand::Mount(WidgetMountSpec {
            instance_id: id,
            widget_id: "iso_counter".to_string(),
            script_path: script_path.clone(),
            size: WidgetSize::Small,
            settings: BTreeMap::new(),
        }));
    }
    std::thread::sleep(Duration::from_millis(200));
    handle.send(WidgetCommand::InvokeCallback(CallbackToken::new(201, 1, "alpha_only")));
    handle.send(WidgetCommand::InvokeCallback(CallbackToken::new(202, 1, "beta_only")));
    std::thread::sleep(Duration::from_millis(200));

    let list = updates.lock().unwrap();
    let latest_201 = list.iter().rev().find(|u| u.instance_id == 201).and_then(|u| u.tree.as_ref()).unwrap();
    let latest_202 = list.iter().rev().find(|u| u.instance_id == 202).and_then(|u| u.tree.as_ref()).unwrap();
    let d1 = format!("{:?}", latest_201.root);
    let d2 = format!("{:?}", latest_202.root);
    assert!(d1.contains("alpha_only") && !d1.contains("beta_only"), "inst 201 leaked: {d1}");
    assert!(d2.contains("beta_only") && !d2.contains("alpha_only"), "inst 202 leaked: {d2}");

    drop(list);
    handle.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deep_link_hardening_and_shortcuts_dev_preset_all_allowed() {
    for bad in [
        "https://127.0.0.1/admin",
        "https://[::1]/",
        "https:///missing-host",
        "https://example.com/a\"b",
        "https://user@example.com/path",
        "ms-settings:unknown-page",
    ] {
        assert!(!is_allowed_deep_link(bad), "disallowed deep link passed: {bad}");
    }
    assert!(is_allowed_deep_link("HTTPS://developer.apple.com/widgets"));

    let logs = HostLogBuffer::new(true);
    let compiled = compile_widget_source("shortcuts_quick.rn", "shortcuts_quick", find_builtin_source("shortcuts_quick").unwrap(), true, Some(&logs)).unwrap();
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    let tel = Arc::new(HostTelemetrySnapshot::default());
    for (preset, slots) in [
        ("system", vec!["open_wifi", "open_sound", "open_bt", "open_display"]),
        ("dev", vec!["open_dev", "open_update", "open_apps", "open_proxy"]),
    ] {
        let mut settings = BTreeMap::new();
        settings.insert("preset".into(), preset.into());
        let settings = Arc::new(settings);
        for slot in slots {
            let res = eval_widget_sandboxed(SandboxEvalRequest {
                compiled: &compiled, instance_id: 301, generation: 1, size: WidgetSize::Medium, dev_mode: true,
                stress_once: None, telemetry: Arc::clone(&tel), settings: Arc::clone(&settings),
                kv_store: Arc::clone(&kv), net_service: Arc::clone(&net), logs: logs.clone(), action_slot: Some(slot),
            });
            assert!(res.actions.iter().any(|a| matches!(a, HostAction::OpenAllowedUri(_))), "{preset}:{slot} failed to emit allowed URI");
        }
    }
}

#[test]
fn concurrent_arc_compiled_widget_eval_isolates_tls_contexts() {
    let src = r#"
        pub fn manifest() { #{ id: "iso", name: "Iso", sizes: ["small"], permissions: ["storage.kv"] } }
        pub fn render(ctx) {
            let tag = ::host::config::get("tag", "none");
            ui::tree(ui::glass_bg(), 60, 0.5, ui::text("t", `${ctx.instance_id}:${tag}`, "body", 12.0, "primary"))
        }
    "#;
    let compiled = Arc::new(compile_widget_source("iso.rn", "iso", src, false, None).unwrap());
    let handles: Vec<_> = (1..=4_u64).map(|idx| {
        let c = Arc::clone(&compiled);
        std::thread::spawn(move || {
            let mut settings = BTreeMap::new();
            settings.insert("tag".into(), format!("thr_{idx}"));
            let res = eval_widget_sandboxed(SandboxEvalRequest {
                compiled: &c, instance_id: idx, generation: 1, size: WidgetSize::Small, dev_mode: false,
                stress_once: None, telemetry: Arc::new(HostTelemetrySnapshot::default()),
                settings: Arc::new(settings), kv_store: Arc::new(WidgetKvStore::in_memory()),
                net_service: Arc::new(SwrNetService::new_headless()), logs: HostLogBuffer::new(false), action_slot: None,
            });
            let dump = format!("{:?}", res.tree.unwrap().root);
            assert!(dump.contains(&format!("{idx}:thr_{idx}")), "cross-thread contamination: {dump}");
        })
    }).collect();
    for h in handles { h.join().unwrap(); }
}

#[test]
fn phase2_builtin_edge_fixes_pomodoro_stocks_reminders_batteries_photos_weather_compute_and_dfs_stress() {
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    let logs = HostLogBuffer::new(false);

    // 1. Focus Pomodoro (#23): expiry resets running=0, raises relevance, single click starts next round
    let pom = compile_widget_source("focus_pomodoro.rn", "focus_pomodoro", find_builtin_source("focus_pomodoro").unwrap(), false, None).unwrap();
    let ns_pom = shell_widgets::instance_kv_namespace("focus_pomodoro", 401);
    kv.set_value(&ns_pom, "running", "1").unwrap();
    kv.set_value(&ns_pom, "touched", "1").unwrap();
    kv.set_value(&ns_pom, "end_unix", "100").unwrap();
    let mut t_en = HostTelemetrySnapshot { locale: "en-US".into(), unix_secs: 105, ..HostTelemetrySnapshot::default() };
    let res_done = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &pom, instance_id: 401, generation: 1, size: WidgetSize::Small, dev_mode: false, stress_once: None,
        telemetry: Arc::new(t_en.clone()), settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv), net_service: Arc::clone(&net), logs: logs.clone(), action_slot: None,
    });
    let pom_tree = res_done.tree.unwrap();
    assert!(pom_tree.smart_relevance_score >= 0.95, "completed pomodoro must boost relevance");
    assert!(format!("{:?}", pom_tree.root).contains("\"Start\""), "completed pomodoro must show Start");
    assert_eq!(kv.get_value(&ns_pom, "running").as_deref(), Some("0"));
    t_en.unix_secs = 110;
    let res_restart = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &pom, instance_id: 401, generation: 1, size: WidgetSize::Small, dev_mode: false, stress_once: None,
        telemetry: Arc::new(t_en), settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv), net_service: Arc::clone(&net), logs: logs.clone(), action_slot: Some("toggle_timer"),
    });
    assert!(format!("{:?}", res_restart.tree.unwrap().root).contains("\"Pause\""), "single click should start next round");

    // 2. Stocks downtrend icon (#24)
    let stk = compile_widget_source("stocks_crypto.rn", "stocks_crypto", find_builtin_source("stocks_crypto").unwrap(), false, None).unwrap();
    let stk_tree = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &stk, instance_id: 402, generation: 1, size: WidgetSize::Large, dev_mode: false, stress_once: None,
        telemetry: Arc::new(HostTelemetrySnapshot::default()), settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv), net_service: Arc::clone(&net), logs: logs.clone(), action_slot: None,
    }).tree.unwrap();
    fn has_downtrend(n: &WidgetNode) -> bool {
        match n {
            WidgetNode::Icon { symbol, .. } => *symbol == SfSymbol::ChartLineDown,
            WidgetNode::Column { children, .. } | WidgetNode::Row { children, .. } | WidgetNode::ZStack { children } => children.iter().any(|c| has_downtrend(&c.node)),
            WidgetNode::CardSection { child, .. } => has_downtrend(&child.node),
            _ => false,
        }
    }
    assert!(has_downtrend(&stk_tree.root.node), "negative stock quote must show ChartLineDowntrend");

    // 3. Reminders stable hash keys across item insertion (#25)
    let rem = compile_widget_source("reminders_tasks.rn", "reminders_tasks", find_builtin_source("reminders_tasks").unwrap(), false, None).unwrap();
    let mut rem_cfg = BTreeMap::new();
    rem_cfg.insert("tasks_list".into(), "Alpha\nBeta".into());
    eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &rem, instance_id: 403, generation: 1, size: WidgetSize::Small, dev_mode: false, stress_once: None,
        telemetry: Arc::new(HostTelemetrySnapshot::default()), settings: Arc::new(rem_cfg),
        kv_store: Arc::clone(&kv), net_service: Arc::clone(&net), logs: logs.clone(), action_slot: Some("task_0"),
    });
    let mut rem_reordered = BTreeMap::new();
    rem_reordered.insert("tasks_list".into(), "Inserted\nAlpha\nBeta".into());
    let rem_after = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &rem, instance_id: 403, generation: 1, size: WidgetSize::Small, dev_mode: false, stress_once: None,
        telemetry: Arc::new(HostTelemetrySnapshot::default()), settings: Arc::new(rem_reordered),
        kv_store: Arc::clone(&kv), net_service: Arc::clone(&net), logs: logs.clone(), action_slot: None,
    }).tree.unwrap();
    let WidgetNode::Column { children, .. } = rem_after.root.node else { panic!("col") };
    assert!(matches!(&children[2].node, WidgetNode::Toggle { label, checked: false, .. } if label == "Inserted"));
    assert!(matches!(&children[3].node, WidgetNode::Toggle { label, checked: true, .. } if label == "Alpha"));

    // 4. Batteries show_names flag (#26)
    let bat = compile_widget_source("batteries_devices.rn", "batteries_devices", find_builtin_source("batteries_devices").unwrap(), false, None).unwrap();
    let mut bat_hide = BTreeMap::new();
    bat_hide.insert("show_names".into(), "false".into());
    let tel_en = Arc::new(HostTelemetrySnapshot { locale: "en-US".into(), ..HostTelemetrySnapshot::default() });
    let bat_shown = format!("{:?}", eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &bat, instance_id: 404, generation: 1, size: WidgetSize::Medium, dev_mode: false, stress_once: None,
        telemetry: Arc::clone(&tel_en), settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv), net_service: Arc::clone(&net), logs: logs.clone(), action_slot: None,
    }).tree.unwrap().root);
    let bat_hidden = format!("{:?}", eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &bat, instance_id: 404, generation: 1, size: WidgetSize::Medium, dev_mode: false, stress_once: None,
        telemetry: Arc::clone(&tel_en), settings: Arc::new(bat_hide),
        kv_store: Arc::clone(&kv), net_service: Arc::clone(&net), logs: logs.clone(), action_slot: None,
    }).tree.unwrap().root);
    assert!(bat_shown.contains("Workstation") && !bat_hidden.contains("Workstation"));

    // 5. Photos negative timestamp (#38) + weather_air read_mask omits SYS_METRICS
    let pho = compile_widget_source("photos_memories.rn", "photos_memories", find_builtin_source("photos_memories").unwrap(), false, None).unwrap();
    let pho_res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &pho, instance_id: 405, generation: 1, size: WidgetSize::Small, dev_mode: false, stress_once: None,
        telemetry: Arc::new(HostTelemetrySnapshot { unix_secs: -10_000, ..HostTelemetrySnapshot::default() }), settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv), net_service: Arc::clone(&net), logs: logs.clone(), action_slot: None,
    });
    assert!(pho_res.trap.is_none() && pho_res.tree.is_some());

    let wx = compile_widget_source("weather_air.rn", "weather_air", find_builtin_source("weather_air").unwrap(), false, None).unwrap();
    assert!(!wx.manifest.permissions.iter().any(|p| p == "sys.metrics"));
    let wx_res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &wx, instance_id: 406, generation: 1, size: WidgetSize::Small, dev_mode: false, stress_once: None,
        telemetry: Arc::clone(&tel_en), settings: Arc::new(BTreeMap::new()),
        kv_store: Arc::clone(&kv), net_service: Arc::clone(&net), logs: logs.clone(), action_slot: None,
    });
    assert_eq!(wx_res.read_mask & read_bits::SYS_METRICS, 0);

    // 6. DFS TextCutOverflow (#36) + compute NaN min_max / lttb 2 (#39)
    let dfs_src = r#"
        pub fn manifest() { #{ id: "dfs", name: "DFS", sizes: ["small"], permissions: ["compute"] } }
        pub fn render(_ctx) {
            let mm = ::host::compute::min_max([0.0 / 0.0]);
            let ds = ::host::compute::lttb([1.0, 2.0, 3.0, 4.0], 2);
            ui::tree(ui::glass_bg(), 60, 0.5, ui::row("r", 4.0, 0.0, "center", [
                ui::icon("i", "sparkles", 14.0, "accent"),
                ui::text("t", `${mm.min},${mm.max}|${ds[0]},${ds[1]}`, "body", 12.0, "primary"),
            ]))
        }
    "#;
    let dfs_c = compile_widget_source("dfs.rn", "dfs", dfs_src, false, None).unwrap();
    let dfs_tree = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &dfs_c, instance_id: 407, generation: 1, size: WidgetSize::Small, dev_mode: false,
        stress_once: Some(WidgetStressKind::TextCutOverflow), telemetry: tel_en, settings: Arc::new(BTreeMap::new()),
        kv_store: kv, net_service: net, logs, action_slot: None,
    }).tree.unwrap();
    let dfs_dump = format!("{:?}", dfs_tree.root);
    assert!(dfs_dump.contains("[STRESS]") && dfs_dump.contains("0.0,0.0|1.0,4.0"), "dfs_dump={dfs_dump}");
}

#[test]
fn perf_benchmark_all_11_builtins_warm_eval() {
    let tel = Arc::new(HostTelemetrySnapshot::default());
    let settings = Arc::new(BTreeMap::new());
    let kv = Arc::new(WidgetKvStore::in_memory());
    let net = Arc::new(SwrNetService::new_headless());
    net.seed_cache_entry(
        "https://api.open-meteo.com/v1/forecast?latitude=31.23&longitude=121.47&current_weather=true",
        r#"{"current_weather":{"temperature":22.0}}"#,
        10,
    );
    let logs = HostLogBuffer::new(false);
    let compiled: Vec<_> = builtin_widgets().iter().map(|spec| {
        let size = if spec.default_size.is_accessory() { WidgetSize::Small } else { spec.default_size };
        (spec.id, size, compile_widget_source(spec.filename, spec.id, spec.source, false, None).unwrap())
    }).collect();

    let mut all_samples = Vec::with_capacity(compiled.len() * 40);
    for (idx, (id, size, comp)) in compiled.iter().enumerate() {
        let req = || SandboxEvalRequest {
            compiled: comp, instance_id: 900 + idx as u64, generation: 1, size: *size, dev_mode: false, stress_once: None,
            telemetry: Arc::clone(&tel), settings: Arc::clone(&settings), kv_store: Arc::clone(&kv),
            net_service: Arc::clone(&net), logs: logs.clone(), action_slot: None,
        };
        for _ in 0..2 {
            let r = eval_widget_sandboxed(req());
            assert!(r.trap.is_none() && r.tree.is_some(), "{id} warmup failed");
        }
        let mut per_widget = Vec::with_capacity(40);
        for _ in 0..40 {
            let t0 = Instant::now();
            let r = eval_widget_sandboxed(req());
            let us = t0.elapsed().as_nanos() as f64 / 1_000.0;
            assert!(r.trap.is_none() && r.tree.is_some(), "{id} eval failed");
            per_widget.push(us);
        }
        per_widget.sort_by(|a, b| a.total_cmp(b));
        println!("builtin_warm_eval_median_us[{id}]={:.3}", per_widget[per_widget.len() / 2]);
        all_samples.extend(per_widget);
    }
    all_samples.sort_by(|a, b| a.total_cmp(b));
    let median_us = all_samples[all_samples.len() / 2];
    println!("builtins_11_warm_eval_median_us={median_us:.3}");
    #[cfg(not(debug_assertions))]
    assert!(median_us < 15.0, "Release 11-builtin warm eval median {median_us:.3} us exceeded 15.0 us target");
}
