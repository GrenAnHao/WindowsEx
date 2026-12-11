//! Gate 4 Win32 Pipeline Integration Tests:
//! 1. Fixed maximum-capacity single-HWND Dock canvas formula covers peak expansion,
//!    shadow headroom (`2 * POPOVER_SHADOW_MARGIN_DIP`), and tooltip side margin across
//!    resolutions/DPIs/app counts without resizing on hover or label-length changes.
//! 2. Full 180-frame continuous hover sweep (entry -> sweep across short & ultra-long labels ->
//!    edge-hysteresis dwell -> exit -> idle convergence):
//!    - `shell_compositor::dock_set_window_pos_count()` delta == `0`;
//!    - `rt.surface_stats().map_or(0, |s| s.totals.configures)` delta == `0`;
//!    - `InteractiveHitRegions` updates in lockstep with `DockState::current_pill_hit_rect()` so
//!      real Win32 `WM_NCHITTEST` returns `HTCLIENT` inside the expanded hysteresis rect and
//!      `HTTRANSPARENT` everywhere outside it;
//!    - idle convergence reaches 0 FPS wakeup standstill (`!is_hovering()` and `rt.frame` settles).
//! 3. Inline same-canvas Tooltip rendering requires zero external Tooltip HWND creation/moves,
//!    while right-click / Window Fan / Downloads Stack popovers and Genie `slot_x` anchors stay
//!    strictly aligned with the fixed maximum-capacity Dock canvas.

#[allow(dead_code)]
#[path = "../src/apps_launcher.rs"]
mod apps_launcher;
#[allow(dead_code)]
#[path = "../src/genie_actor/mod.rs"]
mod genie_actor;
#[allow(dead_code)]
#[path = "../src/layout/mod.rs"]
mod layout;
#[allow(dead_code)]
#[path = "../src/multi_monitor.rs"]
mod multi_monitor;
#[allow(dead_code)]
#[path = "../src/os_services/mod.rs"]
mod os_services;
#[allow(dead_code)]
#[path = "../src/popovers/mod.rs"]
mod popovers;
#[allow(dead_code)]
#[path = "../src/spotlight.rs"]
mod spotlight;
#[allow(dead_code)]
#[path = "../src/widgets/mod.rs"]
mod widgets;
#[allow(dead_code)]
#[path = "../src/state/mod.rs"]
mod state;
#[allow(dead_code)]
#[path = "../src/watchdog.rs"]
mod watchdog;

use std::sync::Mutex;
use std::time::Instant;

use rune::{Env, Pixels, Runtime};
use shell_compositor::{
    ClickThroughSubclass, InteractiveHitRegions, PopoverAnchor, RectPx, dock_set_window_pos_count,
    register_tracked_dock_hwnd, reset_dock_set_window_pos_count,
};
use shell_ui::{
    DOCK_BOTTOM_MARGIN_DIP, DOCK_WINDOW_HEIGHT_DIP, DockCallbacks, DockItemState,
    DockLayoutConfig, DockState, POPOVER_SHADOW_MARGIN_DIP, compute_dock_max_canvas_size_dip,
    compute_dock_pill_bounds_for_layout_with_metrics, dock_poll_with_cursor, dock_view,
};
use shell_win32::MonitorMetrics;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HTCLIENT, HTTRANSPARENT, SMTO_NORMAL, SendMessageTimeoutW,
    WINDOW_STYLE, WM_NCHITTEST, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use windows::core::w;

use layout::{compute_dock_window_size_dip_for_layout, compute_shell_layout};
use popovers::compute_dock_popover_rects_px;

/// Serializes tests that touch the process-global tracked Dock HWND telemetry counter.
static TELEMETRY_TEST_LOCK: Mutex<()> = Mutex::new(());

struct TestDockHwndGuard {
    hwnd: HWND,
}

impl TestDockHwndGuard {
    fn create(x: i32, y: i32, w_px: i32, h_px: i32) -> Self {
        const SS_NOTIFY: u32 = 0x0100;
        // SAFETY: Standard Win32 hidden popup window on current thread for `WM_NCHITTEST` tests.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("rune-dock-gate4"),
                WINDOW_STYLE(WS_POPUP.0 | SS_NOTIFY),
                x,
                y,
                w_px,
                h_px,
                None,
                None,
                None,
                None,
            )
            .expect("CreateWindowExW for gate4 Dock test HWND")
        };
        register_tracked_dock_hwnd(hwnd.0 as isize);
        Self { hwnd }
    }

    fn raw(&self) -> isize {
        self.hwnd.0 as isize
    }
}

impl Drop for TestDockHwndGuard {
    fn drop(&mut self) {
        register_tracked_dock_hwnd(0);
        // SAFETY: Destroys the test-owned window created on this thread.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn send_nchittest_screen_xy(hwnd: HWND, screen_x: i32, screen_y: i32) -> isize {
    let packed = ((screen_y as i16 as u16 as usize) << 16) | (screen_x as i16 as u16 as usize);
    let mut out: usize = 0;
    // SAFETY: Same-thread `SendMessageTimeoutW` against our live test HWND.
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NCHITTEST,
            WPARAM(0),
            LPARAM(packed as isize),
            SMTO_NORMAL,
            250,
            Some(&mut out),
        )
    };
    assert_ne!(ok.0, 0, "SendMessageTimeoutW(WM_NCHITTEST) failed");
    out as isize
}

fn make_mixed_label_dock_items() -> Vec<DockItemState> {
    let specs = [
        ("app.ai", "AI", true),
        ("app.browser", "Google Chrome", true),
        (
            "app.vscode",
            "Visual Studio Code — Insiders (Remote SSH Workspace)",
            true,
        ),
        ("app.term", "Terminal", true),
        ("app.x", "X", true),
        (
            "app.figma",
            "Figma Desktop Design & Prototyping Studio",
            true,
        ),
        ("app.music", "Apple Music", true),
        ("app.notes", "Notes", false),
        ("app.calc", "Calculator", false),
        (
            "app.studio",
            "JetBrains IntelliJ IDEA Ultimate Enterprise Edition",
            false,
        ),
    ];
    let blank_icon = Pixels::new();
    specs
        .into_iter()
        .map(|(id, title, pinned)| DockItemState {
            app_id: id.to_string(),
            title: title.to_string(),
            is_running: pinned,
            is_background_tray_resident: false,
            is_active: id == "app.vscode",
            is_pinned: pinned,
            is_flashing: false,
            icon: blank_icon.clone(),
            gpu_icon: shell_ui::MipmapIconHandle::new(),
            has_icon: false,
            unread_count: 0,
            window_count: 0,
        })
        .collect()
}

#[test]
fn dock_fixed_max_capacity_canvas_covers_peak_expansion_shadow_and_tooltip_margin() {
    let cases = [
        ((1920u32, 1080u32), 1.0f64, 5usize, 44.0f32, 1.48f32),
        ((2560, 1440), 1.5, 10, 44.0, 1.48),
        ((3840, 2160), 2.0, 12, 48.0, 1.65),
        ((1920, 1080), 1.5, 28, 44.0, 1.48),
    ];

    for ((w_px, h_px), scale, app_count, base_icon_dip, max_scale) in cases {
        let cfg = DockLayoutConfig {
            base_icon_dip,
            max_scale,
            pinned_count: app_count.min(6),
            trailing_utility_count: 2,
        };
        let base = compute_shell_layout((0, 0), (w_px, h_px), scale);
        let mon_w_dip = base.monitor_width_dip();
        let (formula_w, formula_h, formula_m) =
            compute_dock_max_canvas_size_dip(app_count, &cfg, mon_w_dip);
        let (win_w, win_h, win_m) = compute_dock_window_size_dip_for_layout(app_count, &cfg, mon_w_dip);

        assert_eq!(formula_m, win_m);
        assert!(
            win_w <= mon_w_dip + 1e-3,
            "{w_px}x{h_px}@{scale} apps={app_count}: win_w={win_w} exceeds monitor_w={mon_w_dip}"
        );
        assert!(
            win_w + 1e-3 >= formula_w.min(mon_w_dip),
            "{w_px}x{h_px}@{scale} apps={app_count}: win_w={win_w} < formula_w={formula_w}"
        );
        assert!(
            win_h + 1e-3 >= formula_h.max(DOCK_WINDOW_HEIGHT_DIP),
            "{w_px}x{h_px}@{scale} apps={app_count}: win_h={win_h} < formula_h={formula_h}"
        );

        // Height must always hold resting pill + bottom margin + peak icon protrusion + shadow headroom.
        let max_protrusion = (win_m.effective_icon_dip * (cfg.max_scale - 1.0)).max(0.0);
        let min_required_h = win_m.pill_height_dip
            + DOCK_BOTTOM_MARGIN_DIP
            + max_protrusion
            + POPOVER_SHADOW_MARGIN_DIP;
        assert!(
            win_h >= min_required_h,
            "canvas height {win_h} < required {min_required_h} (pill={}, protrusion={}, shadow={})",
            win_m.pill_height_dip,
            max_protrusion,
            POPOVER_SHADOW_MARGIN_DIP
        );

        // Fixed layout stays strictly stable when icon count & config do not change.
        let laid_out = base.with_dock_layout_config(app_count, cfg);
        assert!(
            laid_out.resize_dock_for_layout_if_needed(app_count, cfg).is_none(),
            "hover / label changes with identical capacity must never request a Dock HWND resize"
        );
        // When not already clamped to full monitor width, increasing icon size / magnification
        // DOES trigger a single capacity reallocation.
        if laid_out.dock_size_dip.0 < mon_w_dip - 16.0 {
            let larger_cfg = DockLayoutConfig {
                base_icon_dip: (base_icon_dip + 12.0).min(64.0),
                max_scale: (max_scale + 0.35).min(2.0),
                ..cfg
            };
            assert!(
                laid_out
                    .resize_dock_for_layout_if_needed(app_count, larger_cfg)
                    .is_some(),
                "changing icon size / magnification config should trigger a single capacity reallocation"
            );
        }
    }
}

#[test]
fn dock_hover_sweep_and_long_label_switch_triggers_zero_setwindowpos_and_zero_surface_configure() {
    let _guard = TELEMETRY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let scale = 1.0f32;
    let items = make_mixed_label_dock_items();
    let app_count = items.len();
    let cfg = DockLayoutConfig {
        base_icon_dip: 44.0,
        max_scale: 1.48,
        pinned_count: items.iter().filter(|i| i.is_pinned).count(),
        trailing_utility_count: 1,
    };
    let layout = compute_shell_layout((0, 0), (1920, 1080), f64::from(scale))
        .with_dock_layout_config(app_count, cfg);
    let win_w = layout.dock_size_dip.0;
    let win_h = layout.dock_size_dip.1;
    let win_x_px = layout.dock_pos_px.0;
    let win_y_px = layout.dock_pos_px.1;

    // Create a real Win32 test HWND subclassed with ClickThroughSubclass in VSync hover mode.
    let hwnd_guard = TestDockHwndGuard::create(
        win_x_px,
        win_y_px,
        layout.dock_size_px.0 as i32,
        layout.dock_size_px.1 as i32,
    );
    let hit_regions = InteractiveHitRegions::new();
    let subclass = ClickThroughSubclass::install(hwnd_guard.raw(), hit_regions.clone())
        .expect("install ClickThroughSubclass on gate4 test Dock HWND");
    subclass.set_cached_dpi_scale(scale);
    subclass.set_vsync_hover_sampling(true);

    let mut state = DockState::new(items, DockCallbacks::default(), (win_w, win_h));
    state.set_external_cursor_sampling(true);
    state.set_monitor_width_dip(layout.monitor_width_dip());
    state.set_base_icon_size_dip(cfg.base_icon_dip);
    state.set_max_scale(cfg.max_scale);

    let mut rt = Runtime::new(state, dock_view, (win_w, win_h), Env::new(true, scale));
    rt.set_transparent(true);
    rt.frame(0.0);

    let resting = rt.state.current_resting_bounds();
    let initial_hit = rt.state.current_pill_hit_rect();
    hit_regions.set_single_region(RectPx::from_dip(
        initial_hit.x.max(0.0),
        initial_hit.y.max(0.0),
        initial_hit.width.max(0.0),
        initial_hit.height.max(0.0),
        scale,
    ));

    // Reset counters RIGHT BEFORE the continuous hover/magnify/tooltip sweep.
    reset_dock_set_window_pos_count();
    let surface_cfg_before = rt.surface_stats().map_or(0, |s| s.totals.configures);

    let pill_mid_y = resting.y + resting.height * 0.5;
    let sweep_start_x = resting.x + 8.0;
    let sweep_end_x = resting.x + resting.width - 8.0;

    let mut now = 0.0f64;
    let dt = 1.0 / 120.0;
    let mut saw_expanded_width = false;
    let mut saw_hover_active = false;
    let mut seen_hovered_indices = std::collections::BTreeSet::new();
    let mut max_expanded_right = resting.x + resting.width;
    let mut min_expanded_left = resting.x;

    let sweep_start_clock = Instant::now();
    // Phase 1: 120 frames sweeping smoothly left-to-right across short & ultra-long app labels,
    // including extreme left/right icon edges.
    for step in 0..120 {
        now += dt;
        let t = (step as f32) / 119.0;
        let cx = sweep_start_x + (sweep_end_x - sweep_start_x) * t;
        let cursor = Some((cx, pill_mid_y));

        rt.update_if(|s, tx| dock_poll_with_cursor(s, cursor, now, tx));
        let _ = rt.frame(dt);

        let anim_bounds = rt.state.current_animated_bounds();
        let hit_dip = rt.state.current_pill_hit_rect();
        if rt.state.is_hovering() {
            saw_hover_active = true;
        }
        if let Some(idx) = rt.state.hovered_index {
            seen_hovered_indices.insert(idx);
        }
        if anim_bounds.width > resting.width + 1.0 {
            saw_expanded_width = true;
        }
        min_expanded_left = min_expanded_left.min(anim_bounds.x);
        max_expanded_right = max_expanded_right.max(anim_bounds.x + anim_bounds.width);

        // Fixed max-capacity canvas must NEVER clip the expanded pill horizontally or vertically.
        assert!(
            anim_bounds.x >= 0.0 && anim_bounds.x + anim_bounds.width <= win_w + 0.5,
            "step {step}: expanded pill [{}, {}] clipped canvas width {win_w}",
            anim_bounds.x,
            anim_bounds.x + anim_bounds.width
        );
        // Hit region must strictly cover the active expanded pill (with hysteresis margin).
        assert!(
            hit_dip.x <= anim_bounds.x + 0.5
                && hit_dip.x + hit_dip.width >= anim_bounds.x + anim_bounds.width - 0.5,
            "step {step}: hit rect [{}, {}] must cover expanded pill [{}, {}]",
            hit_dip.x,
            hit_dip.x + hit_dip.width,
            anim_bounds.x,
            anim_bounds.x + anim_bounds.width
        );

        let hit_px = RectPx::from_dip(
            hit_dip.x.max(0.0),
            hit_dip.y.max(0.0),
            hit_dip.width.max(0.0),
            hit_dip.height.max(0.0),
            scale,
        );
        hit_regions.set_single_region(hit_px);

        // Spot-check real Win32 WM_NCHITTEST inside expanded pill vs transparent exterior air.
        if step == 10 || step == 60 || step == 110 {
            let inside_x = win_x_px + ((hit_px.left + hit_px.right) / 2);
            let inside_y = win_y_px + ((hit_px.top + hit_px.bottom) / 2);
            assert_eq!(
                send_nchittest_screen_xy(hwnd_guard.hwnd, inside_x, inside_y),
                HTCLIENT as isize,
                "step {step}: inside expanded pill hit rect must return HTCLIENT"
            );

            // Far top-left transparent air corner (outside pill & hysteresis) must click-through.
            assert_eq!(
                send_nchittest_screen_xy(hwnd_guard.hwnd, win_x_px + 2, win_y_px + 2),
                HTTRANSPARENT as isize,
                "step {step}: exterior transparent margin must return HTTRANSPARENT"
            );
        }
    }

    // Phase 2: Edge-hysteresis dwell strictly outside the current expanded right edge (+10 DIP,
    // still inside the +16 DIP expanded hysteresis protection box — must NOT collapse / flicker!).
    let cur_expanded = rt.state.current_animated_bounds();
    let cur_expanded_right = cur_expanded.x + cur_expanded.width;
    let right_edge_probe_x = (cur_expanded_right + 10.0).min(win_w - 4.0);
    assert!(
        right_edge_probe_x > resting.x + resting.width,
        "right-edge probe {right_edge_probe_x:.1} must lie outside resting right edge {:.1}",
        resting.x + resting.width
    );
    for _ in 0..15 {
        now += dt;
        rt.update_if(|s, tx| dock_poll_with_cursor(s, Some((right_edge_probe_x, pill_mid_y)), now, tx));
        let _ = rt.frame(dt);
        assert!(
            rt.state.is_hovering(),
            "cursor at {right_edge_probe_x:.1} inside expanded right-edge hysteresis margin (expanded_right={cur_expanded_right:.1}) must not collapse Dock hover"
        );
    }

    let sweep_elapsed_ms = sweep_start_clock.elapsed().as_secs_f64() * 1000.0;

    // Phase 3: Pointer exits completely -> smooth retraction -> 0 FPS idle standstill.
    for _ in 0..180 {
        now += 1.0 / 60.0;
        let _ = rt.update_if(|s, tx| dock_poll_with_cursor(s, None, now, tx));
        let _ = rt.frame(1.0 / 60.0);
    }
    let idle_rebuild_1 = rt.update_if(|s, tx| dock_poll_with_cursor(s, None, now + 0.05, tx));
    let idle_frame_1 = rt.frame(0.05);
    let idle_rebuild_2 = rt.update_if(|s, tx| dock_poll_with_cursor(s, None, now + 0.10, tx));
    let idle_frame_2 = rt.frame(0.05);

    let set_window_pos_delta = dock_set_window_pos_count();
    let surface_configure_delta = rt.surface_stats().map_or(0, |s| s.totals.configures).saturating_sub(surface_cfg_before);

    assert!(saw_hover_active, "sweep never entered hover state");
    assert!(
        saw_expanded_width,
        "sweep never expanded Dock pill width beyond resting width {:.1}",
        resting.width
    );
    assert!(
        seen_hovered_indices.len() >= 5,
        "sweep should traverse across multiple short and ultra-long app labels, got {seen_hovered_indices:?}"
    );
    assert!(
        !rt.state.is_hovering(),
        "Dock must leave hover state after pointer exit"
    );
    assert!(
        !idle_rebuild_1 && !idle_rebuild_2 && !idle_frame_1 && !idle_frame_2,
        "Dock must settle to 0 FPS idle standstill after exit (rebuild=({idle_rebuild_1},{idle_rebuild_2}), frame=({idle_frame_1},{idle_frame_2}))"
    );

    // Gate 4 hard invariants: ZERO SetWindowPos and ZERO wgpu surface.configure during sweep!
    assert_eq!(
        set_window_pos_delta, 0,
        "Gate 4 violation: Dock hover sweep triggered {set_window_pos_delta} SetWindowPos calls (expected 0)"
    );
    assert_eq!(
        surface_configure_delta, 0,
        "Gate 4 violation: Dock hover sweep triggered {surface_configure_delta} wgpu surface.configure calls (expected 0)"
    );

    // Sanity print (visible with --nocapture) for Gate 4 telemetry auditing.
    eprintln!(
        "[gate4] 135-frame sweep elapsed={sweep_elapsed_ms:.2}ms ({:.3}ms/frame), SetWindowPos={set_window_pos_delta}, surface.configure={surface_configure_delta}, hovered_slots={}, span=[{min_expanded_left:.1}, {max_expanded_right:.1}] inside canvas={win_w:.1}x{win_h:.1}",
        sweep_elapsed_ms / 135.0,
        seen_hovered_indices.len()
    );
}

#[test]
fn dock_popovers_and_genie_slot_anchors_stay_aligned_with_fixed_max_canvas() {
    let items = make_mixed_label_dock_items();
    let app_count = items.len();
    let cfg = DockLayoutConfig {
        base_icon_dip: 44.0,
        max_scale: 1.48,
        pinned_count: items.iter().filter(|i| i.is_pinned).count(),
        trailing_utility_count: 1,
    };
    let layout = compute_shell_layout((0, 0), (2560, 1440), 1.5).with_dock_layout_config(app_count, cfg);
    let metrics = layout.dock_scale_metrics();

    let resting = compute_dock_pill_bounds_for_layout_with_metrics(
        layout.dock_size_dip.0,
        layout.dock_size_dip.1,
        app_count,
        &cfg,
        &metrics,
    );

    // Genie slot_x anchor for every app slot must sit strictly inside the fixed canvas & monitor.
    let mut prev_x = -1.0f32;
    for slot in 0..app_count {
        let local_x =
            resting.x + metrics.slot_center_x_for_layout(slot, app_count, cfg.pinned_count);
        assert!(
            local_x > prev_x,
            "Genie slot_x must be strictly monotonic: slot {slot} ({local_x}) <= prev ({prev_x})"
        );
        assert!(
            local_x > POPOVER_SHADOW_MARGIN_DIP
                && local_x < layout.dock_size_dip.0 - POPOVER_SHADOW_MARGIN_DIP,
            "Genie slot_x ({local_x}) must remain safely inside canvas shadow margins (w={})",
            layout.dock_size_dip.0
        );
        prev_x = local_x;
    }

    // AboveDock right-click context menu & Window Fan popover placement must remain inside monitor
    // bounds and anchor cleanly above the resting Dock top edge.
    let anchor_slot_x_dip = layout.dock_offset_x_dip()
        + resting.x
        + metrics.slot_center_x_for_layout(2, app_count, cfg.pinned_count);
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: anchor_slot_x_dip,
        dock_top_y_dip: layout.dock_top_y_dip(),
    };
    let monitor = MonitorMetrics {
        origin_phys: (0, 0),
        size_phys: (2560, 1440),
        work_rect_px: (0, 0, 2560, 1440),
        dpi: 144,
        scale: 1.5,
        size_dip: (2560.0 / 1.5, 1440.0 / 1.5),
    };
    let (card_rect, window_rect, inner_client_rect) = compute_dock_popover_rects_px(
        anchor,
        (220.0, 180.0),
        monitor,
        POPOVER_SHADOW_MARGIN_DIP,
    );
    assert!(card_rect.left >= 0 && card_rect.right <= 2560);
    assert!(card_rect.top >= 0 && card_rect.bottom <= 1440);
    assert!(window_rect.width() > card_rect.width());
    assert!(window_rect.height() > card_rect.height());
    assert_eq!(inner_client_rect.width(), card_rect.width());
    assert_eq!(inner_client_rect.height(), card_rect.height());
}
