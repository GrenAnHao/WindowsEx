//! Diagnostic: runs the live Dock & Apps Launcher icon pipelines and reports which entries
//! fail (and which tier succeeded). Read-only; never touches the shell.
//! Usage:
//!   `cargo run -p shell-win32 --example icon_probe [AUMID...]`
//!   `cargo run -p shell-win32 --example icon_probe --launcher [--mta]`
use std::collections::HashSet;
use std::time::{Duration, Instant};

use shell_win32::ComGuard;
use shell_win32::icons::{
    extract_icon_for_app, extract_icon_for_shortcut, extract_icon_from_apps_folder,
    extract_icon_from_hwnd, extract_icon_from_path,
};
use shell_win32::indexer::SpotlightIndexer;
use shell_win32::window_tracker::{
    enumerate_taskbar_windows, load_pinned_taskbar_shortcuts, merge_pinned_and_running,
};

fn probe_launcher(use_mta: bool) {
    let _com = if use_mta {
        ComGuard::init_mta()
    } else {
        ComGuard::init_sta()
    };
    let idx = SpotlightIndexer::start();
    let start = Instant::now();
    while !idx.is_ready() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let apps = idx.list_apps_snapshot();
    println!(
        "Launcher catalog count: {} (scan {:?}, mode={})",
        apps.len(),
        start.elapsed(),
        if use_mta { "MTA" } else { "STA" }
    );

    let mut ok = 0usize;
    let mut fail = 0usize;
    let t0 = Instant::now();
    for (i, app) in apps.iter().enumerate() {
        let r = extract_icon_for_shortcut(app.icon_path.as_deref(), app.launch_path.as_deref(), 96);
        match r {
            Ok(_) => ok += 1,
            Err(err) => {
                fail += 1;
                println!(
                    "[{i:3}] FAIL '{}' icon={:?} launch={:?} -> {err}",
                    app.title, app.icon_path, app.launch_path
                );
            }
        }
    }
    println!(
        "TOTAL={} ok={} fail={} elapsed={:?}",
        apps.len(),
        ok,
        fail,
        t0.elapsed()
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--launcher") {
        let use_mta = args.iter().any(|a| a == "--mta");
        probe_launcher(use_mta);
        return;
    }
    for aumid in &args {
        let r = extract_icon_from_apps_folder(aumid, 128);
        println!(
            "AppsFolder '{aumid}' -> {:?}",
            r.map(|i| (i.width, i.height)).map_err(|e| e.to_string())
        );
    }
    let running = enumerate_taskbar_windows();
    let pinned = load_pinned_taskbar_shortcuts();
    let entries = merge_pinned_and_running(&pinned, &running, 0, &HashSet::new());
    for e in &entries {
        let ok = extract_icon_for_app(e, 128);
        let exe_ok = e
            .exe_path
            .as_deref()
            .map(|p| extract_icon_from_path(p, 128).map(|_| ()).map_err(|x| x.to_string()));
        let hwnd_ok: Vec<_> = e
            .hwnds
            .iter()
            .map(|&h| (h, extract_icon_from_hwnd(h).map(|_| ()).map_err(|x| x.to_string())))
            .collect();
        println!(
            "{} | title='{}' app_id='{}' exe={:?}\n    pipeline={:?} exe_tier={:?} hwnd_tier={:?}",
            if ok.is_ok() { "OK  " } else { "FAIL" },
            e.title,
            e.app_id,
            e.exe_path,
            ok.as_ref().map(|i| (i.width, i.height)).map_err(|x| x.to_string()),
            exe_ok,
            hwnd_ok
        );
    }
}
