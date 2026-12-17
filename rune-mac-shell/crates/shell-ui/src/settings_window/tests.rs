use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rune::{Env, Runtime};

use super::{SettingsTab, SettingsWindowCallbacks, SettingsWindowState, settings_window_view};

#[test]
fn settings_window_tabs_render_across_themes_and_emit_callbacks() {
    let close_hits = Arc::new(AtomicUsize::new(0));
    let reset_hits = Arc::new(AtomicUsize::new(0));
    let refr_hits = Arc::new(AtomicUsize::new(0));

    let c_close = Arc::clone(&close_hits);
    let c_reset = Arc::clone(&reset_hits);
    let c_refr = Arc::clone(&refr_hits);

    let st = SettingsWindowState::new(SettingsWindowCallbacks {
        on_close: Some(Arc::new(move || {
            c_close.fetch_add(1, Ordering::SeqCst);
        })),
        on_reset_defaults: Some(Arc::new(move || {
            c_reset.fetch_add(1, Ordering::SeqCst);
        })),
        on_set_refraction_strength: Some(Arc::new(move |_| {
            c_refr.fetch_add(1, Ordering::SeqCst);
        })),
        ..Default::default()
    });
    assert_eq!(st.window_size_dip(), (740.0, 520.0));

    let size = st.window_size_dip();
    let mut rt = Runtime::new(st, settings_window_view, size, Env::new(true, 1.5));
    rt.frame(0.0);

    for (dark, rt_flag) in [(true, false), (false, false), (true, true)] {
        for &tab in &SettingsTab::ALL {
            rt.update(|s, _| {
                s.dark = dark;
                s.reduce_transparency = rt_flag;
                s.select_tab(tab);
            });
            rt.frame(0.0);
        }
    }

    rt.update(|s, _| s.select_tab(SettingsTab::Appearance));
    rt.frame(0.0);
    if let Some((x, y)) = rt.find("settings-row-refraction-strength-inc") {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.glass_refraction_strength, 110);
        assert_eq!(refr_hits.load(Ordering::SeqCst), 1);
    }

    if let Some((x, y)) = rt.find("settings-reset-defaults-btn") {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(reset_hits.load(Ordering::SeqCst), 1);
    }

    if let Some((x, y)) = rt.find("settings-close-btn") {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(close_hits.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn settings_windows_tab_shows_autohide_hint_and_toggles_game_mode() {
    let game_mode_hits = Arc::new(AtomicUsize::new(0));
    let gm_cb = Arc::clone(&game_mode_hits);
    let mut st = SettingsWindowState {
        dock_auto_hide: true,
        callbacks: SettingsWindowCallbacks {
            on_toggle_game_mode: Some(Arc::new(move || {
                gm_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
        ..Default::default()
    };
    st.select_tab(SettingsTab::Windows);
    let size = st.window_size_dip();
    let mut rt = Runtime::new(st, settings_window_view, size, Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(rt.find("settings-row-reserve-dock").is_some());
    assert!(rt.find("settings-row-stage-manager").is_some());
    assert!(rt.find("settings-row-desktop-widgets").is_some());

    let (gx, gy) = rt
        .find("settings-row-game-mode")
        .expect("game mode toggle row");
    assert!(!rt.state.game_mode);
    rt.pointer_down(gx, gy);
    rt.pointer_up(gx, gy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.game_mode);
    assert_eq!(game_mode_hits.load(Ordering::SeqCst), 1);

    for (dark, rt_flag) in [(true, false), (false, false), (true, true)] {
        rt.update(|s, _| {
            s.dark = dark;
            s.reduce_transparency = rt_flag;
        });
        rt.frame(0.0);
        assert!(rt.find("settings-row-game-mode").is_some());
    }
}

#[test]
fn settings_dock_tab_magnify_toggle_and_stepper_transitions() {
    let mag_log = Arc::new(Mutex::new(Vec::<u32>::new()));
    let mag_cb = Arc::clone(&mag_log);

    let mut st = SettingsWindowState::new(SettingsWindowCallbacks {
        on_set_dock_magnify_percent: Some(Arc::new(move |pct| {
            mag_cb.lock().unwrap().push(pct);
        })),
        ..Default::default()
    });
    st.select_tab(SettingsTab::Dock);

    let size = st.window_size_dip();
    let mut rt = Runtime::new(st, settings_window_view, size, Env::new(true, 1.0));
    rt.frame(0.0);

    let (tx, ty) = rt
        .find("settings-row-dock-magnify-toggle")
        .expect("magnify toggle row");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.dock_magnify_percent, 100);

    let (ix, iy) = rt
        .find("settings-row-dock-magnify-inc")
        .expect("magnify inc button");
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.dock_magnify_percent, 120);

    rt.update(|s, _| s.dock_magnify_percent = 190);
    rt.frame(0.0);
    let (ix2, iy2) = rt
        .find("settings-row-dock-magnify-inc")
        .expect("magnify inc to 200");
    rt.pointer_down(ix2, iy2);
    rt.pointer_up(ix2, iy2);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.dock_magnify_percent, 200);

    rt.update(|s, _| s.dock_magnify_percent = 110);
    rt.frame(0.0);
    let (dx, dy) = rt
        .find("settings-row-dock-magnify-dec")
        .expect("magnify dec to 100");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.dock_magnify_percent, 100);

    let (tx2, ty2) = rt
        .find("settings-row-dock-magnify-toggle")
        .expect("magnify toggle back on");
    rt.pointer_down(tx2, ty2);
    rt.pointer_up(tx2, ty2);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.dock_magnify_percent, 148);

    assert_eq!(
        mag_log.lock().unwrap().as_slice(),
        &[100, 120, 200, 100, 148]
    );
}

#[test]
fn settings_card_clips_row_hover_corners_and_uses_subtle_row_hover_and_desktop_title() {
    let dark_hover = crate::colors::settings_row_hover_fill(true);
    let light_hover = crate::colors::settings_row_hover_fill(false);
    assert!(
        dark_hover.a <= 0.10 && light_hover.a <= 0.10,
        "settings row hover fill must stay subtle (dark={}, light={})",
        dark_hover.a,
        light_hover.a
    );
    assert_eq!(
        crate::i18n::UiLocale::ZhCn.strings().settings_window_title,
        "桌面设置"
    );

    let mut st = SettingsWindowState::default();
    st.select_tab(SettingsTab::Dock);
    let size = st.window_size_dip();
    let mut rt = Runtime::new(st, settings_window_view, size, Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(
        rt.presented("settings-sec-dock-items-card-clip").is_some(),
        "settings card interior must be wrapped inside rounded clip container"
    );
}

#[test]
fn settings_dock_tab_dodge_maximized_toggle_and_disabled_hints() {
    let dodge_hits = Arc::new(AtomicUsize::new(0));
    let cb_hits = Arc::clone(&dodge_hits);

    let mut st = SettingsWindowState {
        dock_auto_hide: false,
        reserve_dock_workarea: false,
        dodge_maximized: true,
        callbacks: SettingsWindowCallbacks {
            on_toggle_dodge_maximized: Some(Arc::new(move || {
                cb_hits.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
        ..Default::default()
    };
    st.select_tab(SettingsTab::Dock);

    let size = st.window_size_dip();
    let mut rt = Runtime::new(st, settings_window_view, size, Env::new(true, 1.0));
    rt.frame(0.0);

    let (dx, dy) = rt
        .find("settings-row-dock-dodge-maximized")
        .expect("dodge_maximized toggle row");
    assert!(rt.state.dodge_maximized);
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.dodge_maximized);
    assert_eq!(dodge_hits.load(Ordering::SeqCst), 1);

    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.dodge_maximized);
    assert_eq!(dodge_hits.load(Ordering::SeqCst), 2);

    rt.update(|s, _| {
        s.dock_auto_hide = false;
        s.reserve_dock_workarea = true;
    });
    rt.frame(0.0);
    let (rx, ry) = rt
        .find("settings-row-dock-dodge-maximized")
        .expect("dodge_maximized row when bottom reserved");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.dodge_maximized);
    assert_eq!(dodge_hits.load(Ordering::SeqCst), 2);

    rt.update(|s, _| {
        s.dock_auto_hide = true;
        s.reserve_dock_workarea = false;
    });
    rt.frame(0.0);
    let (ax, ay) = rt
        .find("settings-row-dock-dodge-maximized")
        .expect("dodge_maximized row when auto-hide enabled");
    rt.pointer_down(ax, ay);
    rt.pointer_up(ax, ay);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.dodge_maximized);
    assert_eq!(dodge_hits.load(Ordering::SeqCst), 2);

    for (dark, rt_flag) in [(true, false), (false, false), (true, true)] {
        rt.update(|s, _| {
            s.dark = dark;
            s.reduce_transparency = rt_flag;
        });
        rt.frame(0.0);
        assert!(rt.find("settings-row-dock-dodge-maximized").is_some());
    }
}

#[test]
fn settings_windows_tab_diagnostics_action_buttons_emit_callbacks() {
    let export_hits = Arc::new(AtomicUsize::new(0));
    let copy_hits = Arc::new(AtomicUsize::new(0));
    let open_hits = Arc::new(AtomicUsize::new(0));
    let c_export = Arc::clone(&export_hits);
    let c_copy = Arc::clone(&copy_hits);
    let c_open = Arc::clone(&open_hits);

    let st = SettingsWindowState {
        callbacks: SettingsWindowCallbacks {
            on_export_diagnostics: Some(Arc::new(move || {
                c_export.fetch_add(1, Ordering::SeqCst);
            })),
            on_copy_issue_summary: Some(Arc::new(move || {
                c_copy.fetch_add(1, Ordering::SeqCst);
            })),
            on_open_log_folder: Some(Arc::new(move || {
                c_open.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
        ..Default::default()
    };
    // Verify sidebar one-click export button works immediately on the default Appearance tab.
    let size = st.window_size_dip();
    let mut rt = Runtime::new(st, settings_window_view, size, Env::new(true, 1.0));
    rt.frame(0.0);
    let (sx, sy) = rt
        .find("settings-export-issue-log-btn")
        .expect("sidebar export issue log button");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1.0 / 60.0);
    assert_eq!(export_hits.load(Ordering::SeqCst), 1);

    rt.update(|s, _| {
        s.select_tab(SettingsTab::Windows);
        s.diag_status_text = Some(s.locale.strings().settings_diag_copied_status.to_string());
    });
    rt.frame(0.0);
    let (gx, gy) = rt
        .find("settings-scroll-windows")
        .expect("windows tab scroll viewport");
    rt.wheel_event(rune::WheelEvent::new(0.0, -400.0).at(gx, gy));
    for step in 1..=30 {
        rt.frame(step as f64 / 60.0);
    }
    assert!(rt.find("settings-row-export-diag").is_some());
    assert!(rt.find("settings-row-copy-issue-summary").is_some());
    assert!(rt.find("settings-row-open-logs").is_some());
    assert!(rt.find("settings-diag-status").is_some());

    if let Some((bx, by)) = rt.find("settings-row-export-diag-btn") {
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(1.0 / 60.0);
    }
    if let Some((cx, cy)) = rt.find("settings-row-copy-issue-summary-btn") {
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1.0 / 60.0);
    }
    if let Some((ox, oy)) = rt.find("settings-row-open-logs-btn") {
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(export_hits.load(Ordering::SeqCst), 2);
    assert_eq!(copy_hits.load(Ordering::SeqCst), 1);
    assert_eq!(open_hits.load(Ordering::SeqCst), 1);

    for (dark, rt_flag) in [(true, false), (false, false), (true, true)] {
        rt.update(|s, _| {
            s.dark = dark;
            s.reduce_transparency = rt_flag;
        });
        rt.frame(0.0);
        assert!(rt.find("settings-sec-diagnostics").is_some());
        assert!(rt.find("settings-export-issue-log-btn").is_some());
        assert!(rt.find("settings-diag-status").is_some());
    }
}
