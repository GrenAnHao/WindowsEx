//! Comprehensive regression & contract specification for:
//! 1. Zero-side-effect no-animation bypass (`are_window_animations_disabled()` across all 3
//!    trigger sources: Shell switch / `SPI_GETCLIENTAREAANIMATION == 0` / `iMinAnimate == 0`,
//!    with 0 Genie overlay activations, 0 thumbnail captures, 0 `SetLayeredWindowAttributes`
//!    mutations, and bidirectional `MinAnimateSuppressor` verification).
//! 2. Single-command atomic restore (`WPF_RESTORETOMAXIMIZED` minimized window -> single
//!    `PostMessageW(WM_SYSCOMMAND, SC_RESTORE)` with strictly 0 `ShowWindow`/`ShowWindowAsync`
//!    on success; exact single `ShowWindowAsync(SW_RESTORE)` fallback on `PostMessageW` error
//!    or `IsHungAppWindow == true`; 0 restore commands for non-minimized windows).
//! 3. Z-order idempotent guard (`needs_topmost_raise` + `ensure_shell_overlay_topmost_with`)
//!    and `< 16 ms` same-frame WinEvent coalescing (`0` `SetWindowPos(HWND_TOPMOST)` when
//!    already above all non-Topmost external windows).
//! 4. `PointerDown` (`WM_LBUTTONDOWN`) foreground ownership snapshot immunity against mid-click
//!    focus drift before `WM_LBUTTONUP`, plus drag/cancel/expiry cleanup.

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
#[path = "../src/state/mod.rs"]
mod state;
#[allow(dead_code)]
#[path = "../src/watchdog.rs"]
mod watchdog;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune::{App, AppSpec};
use shell_compositor::{
    GenieRect, SettingChangeEvent, SettingChangeKind, TopmostZOrderOps, WS_EX_TOPMOST_FLAG,
    ensure_shell_overlay_topmost_with, needs_topmost_raise_with,
};
use shell_ui::{
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, DOCK_WINDOW_HEIGHT_DIP, DockState,
    MENUBAR_HEIGHT_DIP, MenuBarState, MotionConfig, PopoverState, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP,
    SPOTLIGHT_WIDTH_DIP, SpotlightState, UiLocale, dock_view, menubar_view, popover_view,
    spotlight_view,
};
use shell_win32::{
    AtomicRestoreOps, AtomicRestoreOutcome, DockAppEntry, DockClickAction, DockClickInput,
    DockModifiers, DockWindowInfo, DockWindowItem, MinAnimateGuard, MinAnimateOps,
    MinAnimateSuppressor, PinStore, RestoreFallbackReason, ShellSettingsStore, ShellWin32Error,
    WindowActionOps, WindowBgraSnapshot, decide_dock_click, execute_dock_click,
    restore_minimized_window_atomic_with,
};

use genie_actor::{
    WindowTransitionOps, execute_minimize_transition_with, execute_pre_capture_with,
    execute_restore_transition_with, execute_unhide_transition_with,
};
use layout::compute_shell_layout;
use state::{
    DOCK_PRESS_RELEASE_GRACE, DOCK_PRESS_SNAPSHOT_MAX_AGE, ShellRuntime,
    TOPMOST_REASSERT_COALESCE_MS, TopmostReassertCoalescer, UiIconStore,
    compute_window_animations_disabled, evaluate_coalesced_topmost_with,
};

// ---------------------------------------------------------------------------
// Test Runtime Harness
// ---------------------------------------------------------------------------

struct TempFilesGuard(Vec<PathBuf>);

impl Drop for TempFilesGuard {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn build_headless_runtime(tag: &str, initial_entries: Vec<DockAppEntry>) -> (Arc<ShellRuntime>, TempFilesGuard) {
    let layout = compute_shell_layout((0, 0), (1920, 1080), 1.0);
    let temp_dir = std::env::temp_dir();
    let pid = std::process::id();
    let settings_path = temp_dir.join(format!("rune_shell_noanim_{tag}_{pid}_settings.json"));
    let pins_path = temp_dir.join(format!("rune_shell_noanim_{tag}_{pid}_pins.json"));
    let _ = std::fs::remove_file(&settings_path);
    let _ = std::fs::remove_file(&pins_path);

    let settings_store = ShellSettingsStore::load_or_default_at(settings_path.clone());
    let pin_store = PinStore::load_or_seed_at(pins_path.clone(), Vec::new);

    let menubar_app = App::new(AppSpec::new(
        "Test MenuBar",
        (1920.0, MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        menubar_view,
    ));
    let dock_app = App::new(AppSpec::new(
        "Test Dock",
        (layout.dock_size_dip.0, DOCK_WINDOW_HEIGHT_DIP),
        DockState::default,
        dock_view,
    ));
    let popover_app = App::new(AppSpec::new(
        "Test Popover",
        (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP),
        PopoverState::default,
        popover_view,
    ));
    let spotlight_app = App::new(AppSpec::new(
        "Test Spotlight",
        (SPOTLIGHT_WIDTH_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0),
        SpotlightState::default,
        spotlight_view,
    ));

    let runtime = Arc::new(ShellRuntime::new(
        layout,
        true,
        Arc::new(UiIconStore::default()),
        menubar_app.handle(),
        dock_app.handle(),
        popover_app.handle(),
        spotlight_app.handle(),
        initial_entries,
        pin_store,
        settings_store,
        UiLocale::EnUs,
        false,
        None,
    ));
    // Establish deterministic OS baseline regardless of the host Windows machine's preferences.
    runtime.set_genie_enabled(true);
    let mut cfg = runtime.current_motion_config();
    cfg.reduce_motion_override = None;
    runtime.apply_motion_config(cfg);
    runtime.sync_os_animation_settings(false, true);

    (runtime, TempFilesGuard(vec![settings_path, pins_path]))
}

fn sample_snapshot(hwnd_w: i32, hwnd_h: i32, is_maximized: bool) -> WindowBgraSnapshot {
    WindowBgraSnapshot {
        bgra: vec![0x80; 4 * 4 * 4],
        width: 4,
        height: 4,
        x_px: 100,
        y_px: 80,
        w_px: hwnd_w,
        h_px: hwnd_h,
        pid: 4242,
        is_maximized,
        seq: 1,
        normal_rect_px: None,
    }
}

// ---------------------------------------------------------------------------
// Mock MinAnimateOps + WindowTransitionOps
// ---------------------------------------------------------------------------

struct MockMinAnimateOps {
    current_value: AtomicI32,
    set_calls: Mutex<Vec<(i32, u32)>>,
}

impl MockMinAnimateOps {
    fn new(initial: i32) -> Arc<Self> {
        Arc::new(Self {
            current_value: AtomicI32::new(initial),
            set_calls: Mutex::new(Vec::new()),
        })
    }

    fn set_calls(&self) -> Vec<(i32, u32)> {
        self.set_calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn current(&self) -> i32 {
        self.current_value.load(Ordering::Acquire)
    }
}

impl MinAnimateOps for MockMinAnimateOps {
    fn get_min_animate(&self) -> Option<i32> {
        Some(self.current_value.load(Ordering::Acquire))
    }

    fn set_min_animate(&self, value: i32, update_flags: u32) -> bool {
        self.current_value.store(value, Ordering::Release);
        self.set_calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((value, update_flags));
        true
    }
}

struct RecordingTransitionOps {
    min_animate_ops: Arc<MockMinAnimateOps>,
    genie_overlay_activations: usize,
    thumbnail_captures: usize,
    layered_attr_mutations: usize,
    minimized_hwnds: Vec<isize>,
    restored_hwnds: Vec<isize>,
    unhidden_groups: Vec<(isize, Vec<isize>)>,
}

impl RecordingTransitionOps {
    fn new(orig_min_animate: i32) -> Self {
        Self {
            min_animate_ops: MockMinAnimateOps::new(orig_min_animate),
            genie_overlay_activations: 0,
            thumbnail_captures: 0,
            layered_attr_mutations: 0,
            minimized_hwnds: Vec::new(),
            restored_hwnds: Vec::new(),
            unhidden_groups: Vec::new(),
        }
    }
}

impl WindowTransitionOps for RecordingTransitionOps {
    type MinAnimateGuard = MinAnimateGuard<Arc<MockMinAnimateOps>>;

    fn suppress_min_animate(&mut self) -> Self::MinAnimateGuard {
        MinAnimateSuppressor::suppress_with_ops_and_delay(
            Arc::clone(&self.min_animate_ops),
            Duration::ZERO,
        )
    }

    fn capture_thumbnail(&mut self, _hwnd: isize) -> Option<WindowBgraSnapshot> {
        self.thumbnail_captures += 1;
        Some(sample_snapshot(1280, 720, false))
    }

    fn play_genie_overlay(
        &mut self,
        _snapshot: &WindowBgraSnapshot,
        _icon_rect: GenieRect,
        _dock_hwnd: isize,
        _duration_ms: u32,
        _reverse: bool,
        handoff: &mut dyn FnMut(),
    ) -> Result<(), String> {
        self.genie_overlay_activations += 1;
        handoff();
        Ok(())
    }

    fn set_layered_window_attributes(&mut self, _hwnd: isize, _alpha: u8) {
        self.layered_attr_mutations += 1;
    }

    fn minimize_single_window(&mut self, hwnd: isize) {
        self.minimized_hwnds.push(hwnd);
    }

    fn restore_or_reopen(&mut self, hwnd: isize, _relaunch_path: Option<&Path>) {
        self.restored_hwnds.push(hwnd);
    }

    fn unhide_and_focus_direct(
        &mut self,
        focus_hwnd: isize,
        unhide_hwnds: &[isize],
        _z_order_back_to_front: &[isize],
    ) {
        self.unhidden_groups
            .push((focus_hwnd, unhide_hwnds.to_vec()));
    }
}

// ---------------------------------------------------------------------------
// 1. No-Animation 100% Physical Bypass Assertions
// ---------------------------------------------------------------------------

#[test]
fn no_animation_bypass_covers_all_three_triggers_with_zero_overlay_capture_layered_and_exact_spi_sync() {
    // Pure predicate matrix covering all 3 independent disable sources:
    // (1) Shell switch (`!genie_enabled` / `reduce_motion_override == Some(true)` / `effective_rm`),
    // (2) OS `SPI_GETCLIENTAREAANIMATION == false`,
    // (3) OS `SPI_GETANIMATION` `iMinAnimate == 0`.
    assert!(!compute_window_animations_disabled(true, None, false, true, true));
    assert!(compute_window_animations_disabled(false, None, false, true, true));
    assert!(compute_window_animations_disabled(true, Some(true), true, true, true));
    assert!(compute_window_animations_disabled(true, Some(false), false, false, true));
    assert!(compute_window_animations_disabled(true, Some(false), false, true, false));

    let (rt, _guard) = build_headless_runtime("bypass_matrix", Vec::new());
    let shared_flag = rt.window_animations_disabled_flag();
    assert!(!rt.are_window_animations_disabled());
    assert!(!shared_flag.load(Ordering::Acquire));

    // Confirm WM_SETTINGCHANGE classifier recognizes SPI_SETANIMATION (0x0049),
    // SPI_SETCLIENTAREAANIMATION (0x1043), and "WindowMetrics".
    let ev_min_anim = SettingChangeEvent::from_raw(0x0049, None);
    assert_eq!(ev_min_anim.kind, SettingChangeKind::WindowAnimation);
    assert!(ev_min_anim.affects_window_animations());
    assert!(SettingChangeEvent::from_raw(0x1043, None).affects_window_animations());
    assert!(SettingChangeEvent::from_raw(0, Some("WindowMetrics".into())).affects_window_animations());

    let icon_rect = GenieRect {
        x: 900.0,
        y: 1020.0,
        w: 48.0,
        h: 48.0,
    };

    // Case A: Trigger 1 — Shell disables animations (`reduce_motion_override = Some(true)` or
    // `!genie_enabled`) while OS `orig_min_animate == 1`.
    // Must perform 0 Genie overlay activations, 0 thumbnail captures, 0 layered mutations,
    // AND silently suppress OS `iMinAnimate` 1 -> 0 during the command then restore 1 on Drop!
    {
        let cfg = MotionConfig {
            reduce_motion_override: Some(true),
            ..MotionConfig::default()
        };
        rt.apply_motion_config(cfg);
        assert!(rt.are_window_animations_disabled());
        assert!(shared_flag.load(Ordering::Acquire));

        let mut ops = RecordingTransitionOps::new(1);
        assert!(execute_pre_capture_with(&mut ops, rt.are_window_animations_disabled(), 0x1001).is_none());

        // Multi-window foreground app: primary = 0x1001, secondary = [0x1002, 0x1003].
        // Must minimize secondary windows first, primary last!
        execute_minimize_transition_with(
            &mut ops,
            rt.are_window_animations_disabled(),
            0x1001,
            &[0x1001, 0x1002, 0x1003],
            Some(sample_snapshot(1200, 800, false)),
            icon_rect,
            0x9000,
            495,
            true,
        );
        // Hook-originated minimize while disabled must be a complete no-op.
        execute_minimize_transition_with(
            &mut ops,
            rt.are_window_animations_disabled(),
            0x1004,
            &[0x1004],
            Some(sample_snapshot(1200, 800, false)),
            icon_rect,
            0x9000,
            495,
            false,
        );
        // Restore with a cached snapshot must STILL 100% bypass Genie overlay & skip delayed pre-capture.
        let arm_recapture = execute_restore_transition_with(
            &mut ops,
            rt.are_window_animations_disabled(),
            0x1001,
            None,
            Some(sample_snapshot(1200, 800, true)),
            icon_rect,
            0x9000,
            497,
        );
        assert!(!arm_recapture, "no-animation restore must not arm delayed pre-capture");

        assert_eq!(ops.genie_overlay_activations, 0, "Genie overlay activations must be 0");
        assert_eq!(ops.thumbnail_captures, 0, "thumbnail captures must be 0");
        assert_eq!(ops.layered_attr_mutations, 0, "SetLayeredWindowAttributes mutations must be 0");
        assert_eq!(
            ops.minimized_hwnds,
            vec![0x1003, 0x1002, 0x1001],
            "secondary windows must minimize back-to-front before foreground primary window"
        );
        assert_eq!(ops.restored_hwnds, vec![0x1001]);
        // OS `orig_min_animate == 1` -> silently suppressed to 0 (flags=0) and restored to 1 for
        // each of the 2 direct commands (explicit minimize + restore).
        assert_eq!(
            ops.min_animate_ops.set_calls(),
            vec![(0, 0), (1, 0), (0, 0), (1, 0)],
            "Shell-only disable with OS iMinAnimate==1 must silently suppress 1->0->1 with flags=0"
        );
        assert_eq!(ops.min_animate_ops.current(), 1);
    }

    // Also verify Shell `!genie_enabled` trigger independently.
    {
        let cfg = MotionConfig {
            reduce_motion_override: None,
            ..MotionConfig::default()
        };
        rt.apply_motion_config(cfg);
        rt.set_genie_enabled(false);
        assert!(rt.are_window_animations_disabled());
        assert!(shared_flag.load(Ordering::Acquire));

        let mut ops = RecordingTransitionOps::new(1);
        let arm_unhide = execute_unhide_transition_with(
            &mut ops,
            rt.are_window_animations_disabled(),
            0x2001,
            &[0x2001, 0x2002],
            &[0x2002, 0x2001],
            Some(sample_snapshot(1000, 700, false)),
            icon_rect,
            0x9000,
            497,
        );
        assert!(!arm_unhide);
        assert_eq!(ops.genie_overlay_activations, 0);
        assert_eq!(ops.thumbnail_captures, 0);
        assert_eq!(ops.layered_attr_mutations, 0);
        assert_eq!(ops.min_animate_ops.set_calls(), vec![(0, 0), (1, 0)]);
        assert_eq!(ops.min_animate_ops.current(), 1);

        rt.set_genie_enabled(true);
        assert!(!rt.are_window_animations_disabled());
    }

    // Case B: Trigger 2 — OS `SPI_GETCLIENTAREAANIMATION == false` (`os_reduce_motion = true`)
    // with OS `orig_min_animate == 0` -> 0 Genie, 0 capture, 0 layered, 0 `SPI_SETANIMATION`!
    {
        rt.sync_os_animation_settings(true, false);
        assert!(rt.are_window_animations_disabled());
        assert!(shared_flag.load(Ordering::Acquire));

        let mut ops = RecordingTransitionOps::new(0);
        assert!(execute_pre_capture_with(&mut ops, rt.are_window_animations_disabled(), 0x3001).is_none());
        execute_minimize_transition_with(
            &mut ops,
            rt.are_window_animations_disabled(),
            0x3001,
            &[0x3001],
            Some(sample_snapshot(800, 600, false)),
            icon_rect,
            0x9000,
            495,
            true,
        );
        let arm_recapture = execute_restore_transition_with(
            &mut ops,
            rt.are_window_animations_disabled(),
            0x3001,
            None,
            Some(sample_snapshot(800, 600, false)),
            icon_rect,
            0x9000,
            497,
        );
        assert!(!arm_recapture);
        assert_eq!(ops.genie_overlay_activations, 0);
        assert_eq!(ops.thumbnail_captures, 0);
        assert_eq!(ops.layered_attr_mutations, 0);
        assert!(
            ops.min_animate_ops.set_calls().is_empty(),
            "when OS orig_min_animate == 0, SPI_SETANIMATION call count must be strictly 0"
        );
        assert_eq!(ops.min_animate_ops.current(), 0);
    }

    // Case C: Trigger 3 — OS `SPI_GETANIMATION` `iMinAnimate == 0` while `SPI_GETCLIENTAREAANIMATION`
    // is `true` and Shell switches are enabled -> STILL disabled, 0 Genie / 0 capture / 0 layered /
    // 0 `SPI_SETANIMATION`!
    {
        rt.sync_os_animation_settings(false, false);
        assert!(rt.are_window_animations_disabled());
        assert!(shared_flag.load(Ordering::Acquire));

        let mut ops = RecordingTransitionOps::new(0);
        assert!(execute_pre_capture_with(&mut ops, rt.are_window_animations_disabled(), 0x4001).is_none());
        execute_minimize_transition_with(
            &mut ops,
            rt.are_window_animations_disabled(),
            0x4001,
            &[0x4001],
            Some(sample_snapshot(900, 700, false)),
            icon_rect,
            0x9000,
            495,
            true,
        );
        let arm_recapture = execute_restore_transition_with(
            &mut ops,
            rt.are_window_animations_disabled(),
            0x4001,
            None,
            Some(sample_snapshot(900, 700, false)),
            icon_rect,
            0x9000,
            497,
        );
        assert!(!arm_recapture);
        assert_eq!(ops.genie_overlay_activations, 0);
        assert_eq!(ops.thumbnail_captures, 0);
        assert_eq!(ops.layered_attr_mutations, 0);
        assert!(
            ops.min_animate_ops.set_calls().is_empty(),
            "when OS iMinAnimate == 0, SPI_SETANIMATION must never be called or flipped back to 1"
        );
        assert_eq!(ops.min_animate_ops.current(), 0);
    }

    // Positive control: restoring OS settings back to animated (`WM_SETTINGCHANGE`) re-enables
    // pre-capture & Genie overlay cleanly.
    {
        rt.sync_os_animation_settings(false, true);
        assert!(!rt.are_window_animations_disabled());
        assert!(!shared_flag.load(Ordering::Acquire));

        let mut ops = RecordingTransitionOps::new(1);
        let snap = execute_pre_capture_with(&mut ops, rt.are_window_animations_disabled(), 0x5001);
        assert!(snap.is_some());
        execute_minimize_transition_with(
            &mut ops,
            rt.are_window_animations_disabled(),
            0x5001,
            &[0x5001],
            snap.clone(),
            icon_rect,
            0x9000,
            495,
            true,
        );
        let arm_recapture = execute_restore_transition_with(
            &mut ops,
            rt.are_window_animations_disabled(),
            0x5001,
            None,
            snap,
            icon_rect,
            0x9000,
            497,
        );
        assert!(arm_recapture);
        assert_eq!(ops.thumbnail_captures, 1);
        assert_eq!(ops.genie_overlay_activations, 2);
    }
}

// ---------------------------------------------------------------------------
// 2. Single-Command Atomic Restore Anti-Double-Fire Assertions
// ---------------------------------------------------------------------------

struct MockAtomicRestoreOps {
    is_valid: bool,
    is_iconic: bool,
    wpf_restore_to_maximized: bool,
    owner_pid: u32,
    is_hung: bool,
    fail_post_sc_restore: bool,
    allow_fg_pids: Vec<u32>,
    sc_restore_calls: usize,
    show_window_async_calls: usize,
    activate_non_minimized_calls: usize,
    call_log: Vec<&'static str>,
}

impl MockAtomicRestoreOps {
    fn minimized_maximized_window(owner_pid: u32) -> Self {
        Self {
            is_valid: true,
            is_iconic: true,
            wpf_restore_to_maximized: true,
            owner_pid,
            is_hung: false,
            fail_post_sc_restore: false,
            allow_fg_pids: Vec::new(),
            sc_restore_calls: 0,
            show_window_async_calls: 0,
            activate_non_minimized_calls: 0,
            call_log: Vec::new(),
        }
    }
}

impl AtomicRestoreOps for MockAtomicRestoreOps {
    fn is_window(&self, _hwnd: isize) -> bool {
        self.is_valid
    }

    fn is_iconic(&self, _hwnd: isize) -> bool {
        self.is_iconic
    }

    fn window_owner_pid(&self, _hwnd: isize) -> u32 {
        self.owner_pid
    }

    fn is_hung_app_window(&self, _hwnd: isize) -> bool {
        self.is_hung
    }

    fn allow_set_foreground_window(&mut self, owner_pid: u32) -> bool {
        self.allow_fg_pids.push(owner_pid);
        self.call_log.push("AllowSetForegroundWindow");
        true
    }

    fn post_syscommand_restore(&mut self, _hwnd: isize) -> shell_win32::Result<()> {
        self.sc_restore_calls += 1;
        self.call_log.push("PostMessageW(SC_RESTORE)");
        if self.fail_post_sc_restore {
            return Err(ShellWin32Error::Win32 {
                context: "PostMessageW(SC_RESTORE)",
                message: "ERROR_ACCESS_DENIED (5)".into(),
            });
        }
        // Restoring a WPF_RESTORETOMAXIMIZED window via single SC_RESTORE keeps maximized state.
        self.is_iconic = false;
        assert!(self.wpf_restore_to_maximized);
        Ok(())
    }

    fn show_window_async_restore(&mut self, _hwnd: isize) -> shell_win32::Result<()> {
        self.show_window_async_calls += 1;
        self.call_log.push("ShowWindowAsync(SW_RESTORE)");
        self.is_iconic = false;
        Ok(())
    }

    fn activate_non_minimized_window(&mut self, _hwnd: isize) -> shell_win32::Result<()> {
        self.activate_non_minimized_calls += 1;
        self.call_log.push("ActivateNonMinimized");
        Ok(())
    }
}

#[test]
fn single_command_atomic_restore_prevents_sc_restore_plus_sw_restore_double_fire() {
    // 1. Minimized window with WPF_RESTORETOMAXIMIZED -> PostMessageW(SC_RESTORE) succeeds:
    //    ShowWindow/ShowWindowAsync call count MUST be strictly 0!
    let mut ops = MockAtomicRestoreOps::minimized_maximized_window(7777);
    let outcome = restore_minimized_window_atomic_with(&mut ops, 0xABCD).expect("atomic restore");
    assert_eq!(outcome, AtomicRestoreOutcome::SysCommandRestore);
    assert_eq!(ops.allow_fg_pids, vec![7777]);
    assert_eq!(ops.sc_restore_calls, 1);
    assert_eq!(
        ops.show_window_async_calls, 0,
        "ShowWindow/ShowWindowAsync MUST NOT fire when PostMessageW(SC_RESTORE) succeeds"
    );
    assert_eq!(
        ops.call_log,
        vec!["AllowSetForegroundWindow", "PostMessageW(SC_RESTORE)"]
    );

    // 2. PostMessageW(SC_RESTORE) fails (e.g., UIPI ERROR_ACCESS_DENIED) -> fallback single
    //    ShowWindowAsync(SW_RESTORE).
    let mut uipi_ops = MockAtomicRestoreOps::minimized_maximized_window(8888);
    uipi_ops.fail_post_sc_restore = true;
    let outcome = restore_minimized_window_atomic_with(&mut uipi_ops, 0xABCE).expect("fallback");
    assert_eq!(
        outcome,
        AtomicRestoreOutcome::FallbackShowWindowAsync {
            reason: RestoreFallbackReason::PostMessageFailed
        }
    );
    assert_eq!(uipi_ops.sc_restore_calls, 1);
    assert_eq!(uipi_ops.show_window_async_calls, 1);
    assert_eq!(
        uipi_ops.call_log,
        vec![
            "AllowSetForegroundWindow",
            "PostMessageW(SC_RESTORE)",
            "ShowWindowAsync(SW_RESTORE)",
        ]
    );

    // 3. Hung window (`IsHungAppWindow == true`) -> skip SC_RESTORE and use single
    //    ShowWindowAsync(SW_RESTORE).
    let mut hung_ops = MockAtomicRestoreOps::minimized_maximized_window(9999);
    hung_ops.is_hung = true;
    let outcome = restore_minimized_window_atomic_with(&mut hung_ops, 0xABCF).expect("hung fallback");
    assert_eq!(
        outcome,
        AtomicRestoreOutcome::FallbackShowWindowAsync {
            reason: RestoreFallbackReason::HungWindow
        }
    );
    assert_eq!(hung_ops.sc_restore_calls, 0);
    assert_eq!(hung_ops.show_window_async_calls, 1);
    assert_eq!(
        hung_ops.call_log,
        vec!["AllowSetForegroundWindow", "ShowWindowAsync(SW_RESTORE)"]
    );

    // 4. Non-minimized window (`IsIconic == false`) -> NEVER send SC_RESTORE or SW_RESTORE!
    let mut visible_ops = MockAtomicRestoreOps::minimized_maximized_window(5555);
    visible_ops.is_iconic = false;
    let outcome = restore_minimized_window_atomic_with(&mut visible_ops, 0xABD0).expect("focus");
    assert_eq!(outcome, AtomicRestoreOutcome::AlreadyRestoredFocused);
    assert_eq!(visible_ops.sc_restore_calls, 0);
    assert_eq!(visible_ops.show_window_async_calls, 0);
    assert_eq!(visible_ops.activate_non_minimized_calls, 1);
}

struct MockDockClickAtomicOps {
    sc_restore_calls: usize,
    sw_restore_calls: usize,
    allow_fg_calls: usize,
    minimized_order: Vec<isize>,
}

impl WindowActionOps for MockDockClickAtomicOps {
    fn launch_app(&mut self, _path: &Path) -> shell_win32::Result<()> {
        Ok(())
    }

    fn reveal_in_explorer(&mut self, _path: &Path) -> shell_win32::Result<()> {
        Ok(())
    }

    fn minimize_app_windows(&mut self, hwnds: &[isize]) -> shell_win32::Result<()> {
        self.minimized_order.extend_from_slice(hwnds);
        Ok(())
    }

    fn restore_minimized_window(&mut self, hwnd: isize) -> shell_win32::Result<()> {
        let _ = shell_win32::execute_atomic_restore_via_window_ops(self, hwnd)?;
        Ok(())
    }

    fn bring_to_front_preserving_z_order(&mut self, _hwnds: &[isize]) -> shell_win32::Result<()> {
        Ok(())
    }

    fn focus_window(&mut self, _hwnd: isize) -> shell_win32::Result<()> {
        Ok(())
    }

    fn hide_app_windows(&mut self, _app_id: &str, _hwnds: &[isize]) -> shell_win32::Result<()> {
        Ok(())
    }

    fn unhide_windows(&mut self, _hwnds: &[isize]) -> shell_win32::Result<()> {
        Ok(())
    }

    fn switch_to_previous_app(
        &mut self,
        _unhide_hwnds: &[isize],
        _z_order_back_to_front: &[isize],
        _focus_hwnd: Option<isize>,
    ) -> shell_win32::Result<()> {
        Ok(())
    }

    fn is_window_iconic(&self, _hwnd: isize) -> bool {
        true
    }

    fn window_owner_pid(&self, _hwnd: isize) -> u32 {
        31337
    }

    fn is_hung_app_window(&self, _hwnd: isize) -> bool {
        false
    }

    fn allow_set_foreground_window(&mut self, _owner_pid: u32) -> bool {
        self.allow_fg_calls += 1;
        true
    }

    fn post_syscommand_restore(&mut self, _hwnd: isize) -> shell_win32::Result<()> {
        self.sc_restore_calls += 1;
        Ok(())
    }

    fn show_window_async_restore(&mut self, _hwnd: isize) -> shell_win32::Result<()> {
        self.sw_restore_calls += 1;
        Ok(())
    }
}

#[test]
fn dock_click_execute_dispatches_atomic_single_command_restore_and_secondary_first_minimize() {
    let restore_input = DockClickInput {
        app_id: "code".into(),
        exe_path: None,
        launch_path: None,
        is_running: true,
        is_foreground_app: false,
        windows: vec![DockWindowInfo {
            hwnd: 0x7001,
            is_minimized: true,
            is_hidden: false,
            last_active_seq: 10,
            last_minimized_seq: 20,
        }],
        previous_app_windows: Vec::new(),
        other_apps_windows: Vec::new(),
        modifiers: DockModifiers::default(),
        launch_anim_enabled: false,
    };
    let mut ops = MockDockClickAtomicOps {
        sc_restore_calls: 0,
        sw_restore_calls: 0,
        allow_fg_calls: 0,
        minimized_order: Vec::new(),
    };
    let outcome = execute_dock_click(&mut ops, &restore_input).expect("execute restore");
    assert_eq!(
        outcome.action,
        DockClickAction::RestoreMostRecentlyMinimized { hwnd: 0x7001 }
    );
    assert_eq!(ops.allow_fg_calls, 1);
    assert_eq!(ops.sc_restore_calls, 1);
    assert_eq!(ops.sw_restore_calls, 0, "must never double-fire SW_RESTORE");

    // Foreground multi-window app minimize -> secondary first, primary last.
    let min_input = DockClickInput {
        app_id: "code".into(),
        exe_path: None,
        launch_path: None,
        is_running: true,
        is_foreground_app: true,
        windows: vec![
            DockWindowInfo {
                hwnd: 0x7101,
                is_minimized: false,
                is_hidden: false,
                last_active_seq: 30, // primary foreground
                last_minimized_seq: 0,
            },
            DockWindowInfo {
                hwnd: 0x7102,
                is_minimized: false,
                is_hidden: false,
                last_active_seq: 10, // secondary
                last_minimized_seq: 0,
            },
            DockWindowInfo {
                hwnd: 0x7103,
                is_minimized: false,
                is_hidden: false,
                last_active_seq: 20, // secondary
                last_minimized_seq: 0,
            },
        ],
        previous_app_windows: Vec::new(),
        other_apps_windows: Vec::new(),
        modifiers: DockModifiers::default(),
        launch_anim_enabled: false,
    };
    let min_outcome = execute_dock_click(&mut ops, &min_input).expect("execute minimize");
    assert!(matches!(
        min_outcome.action,
        DockClickAction::MinimizeForegroundApp {
            primary_hwnd: 0x7101,
            ..
        }
    ));
    assert_eq!(ops.minimized_order.last(), Some(&0x7101));
    assert_eq!(ops.minimized_order.len(), 3);
}

// ---------------------------------------------------------------------------
// 3. Z-Order Idempotent Guard + <16ms WinEvent Coalescing Assertions
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct MockWinNode {
    pid: u32,
    ex_style: u32,
    visible: bool,
    cloaked: bool,
}

struct MockTopmostStack {
    self_pid: u32,
    /// Ordered top-most (`index 0`) to bottom-most (`index len-1`).
    z_order: Mutex<Vec<isize>>,
    nodes: Mutex<HashMap<isize, MockWinNode>>,
    swp_topmost_calls: AtomicUsize,
}

impl MockTopmostStack {
    fn new(self_pid: u32, stack: Vec<(isize, MockWinNode)>) -> Self {
        let mut z_order = Vec::with_capacity(stack.len());
        let mut nodes = HashMap::with_capacity(stack.len());
        for (h, n) in stack {
            z_order.push(h);
            nodes.insert(h, n);
        }
        Self {
            self_pid,
            z_order: Mutex::new(z_order),
            nodes: Mutex::new(nodes),
            swp_topmost_calls: AtomicUsize::new(0),
        }
    }

    fn swp_calls(&self) -> usize {
        self.swp_topmost_calls.load(Ordering::Acquire)
    }

    fn move_to_top(&self, hwnd: isize) {
        let mut z = self.z_order.lock().unwrap_or_else(|e| e.into_inner());
        z.retain(|&h| h != hwnd);
        z.insert(0, hwnd);
    }
}

impl TopmostZOrderOps for MockTopmostStack {
    fn current_process_id(&self) -> u32 {
        self.self_pid
    }

    fn is_window(&self, hwnd: isize) -> bool {
        self.nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&hwnd)
    }

    fn window_ex_style(&self, hwnd: isize) -> u32 {
        self.nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&hwnd)
            .map_or(0, |n| n.ex_style)
    }

    fn window_process_id(&self, hwnd: isize) -> u32 {
        self.nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&hwnd)
            .map_or(0, |n| n.pid)
    }

    fn is_window_visible(&self, hwnd: isize) -> bool {
        self.nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&hwnd)
            .is_some_and(|n| n.visible)
    }

    fn is_window_cloaked(&self, hwnd: isize) -> bool {
        self.nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&hwnd)
            .is_some_and(|n| n.cloaked)
    }

    fn prev_z_order_window(&self, hwnd: isize) -> Option<isize> {
        let z = self.z_order.lock().unwrap_or_else(|e| e.into_inner());
        let idx = z.iter().position(|&h| h == hwnd)?;
        idx.checked_sub(1).map(|prev| z[prev])
    }

    fn set_window_topmost(&self, hwnd: isize) -> shell_compositor::Result<()> {
        self.swp_topmost_calls.fetch_add(1, Ordering::AcqRel);
        if let Some(node) = self
            .nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&hwnd)
        {
            node.ex_style |= WS_EX_TOPMOST_FLAG;
        }
        self.move_to_top(hwnd);
        Ok(())
    }
}

#[test]
fn topmost_zorder_idempotent_guard_and_same_frame_coalescing_emit_zero_spurious_swp() {
    const SELF_PID: u32 = 1000;
    const EXT_PID: u32 = 2000;
    const MENUBAR_HWND: isize = 0x100;
    const DOCK_HWND: isize = 0x101;
    const SYSTEM_TOPMOST_HWND: isize = 0x201;
    const CLOAKED_GHOST_HWND: isize = 0x202;
    const HIDDEN_EXT_HWND: isize = 0x203;
    const NORMAL_EXT_HWND: isize = 0x301;

    // Stack (top -> bottom):
    // 1. External legal WS_EX_TOPMOST overlay (e.g. IME/Magnifier)
    // 2. External DWM-cloaked UWP shell ghost
    // 3. External hidden window
    // 4. Own MenuBar (WS_EX_TOPMOST)
    // 5. Own Dock (WS_EX_TOPMOST)
    // 6. External visible normal app window (BELOW shell overlays)
    let stack = MockTopmostStack::new(
        SELF_PID,
        vec![
            (
                SYSTEM_TOPMOST_HWND,
                MockWinNode {
                    pid: EXT_PID,
                    ex_style: WS_EX_TOPMOST_FLAG,
                    visible: true,
                    cloaked: false,
                },
            ),
            (
                CLOAKED_GHOST_HWND,
                MockWinNode {
                    pid: EXT_PID,
                    ex_style: 0,
                    visible: true,
                    cloaked: true,
                },
            ),
            (
                HIDDEN_EXT_HWND,
                MockWinNode {
                    pid: EXT_PID,
                    ex_style: 0,
                    visible: false,
                    cloaked: false,
                },
            ),
            (
                MENUBAR_HWND,
                MockWinNode {
                    pid: SELF_PID,
                    ex_style: WS_EX_TOPMOST_FLAG,
                    visible: true,
                    cloaked: false,
                },
            ),
            (
                DOCK_HWND,
                MockWinNode {
                    pid: SELF_PID,
                    ex_style: WS_EX_TOPMOST_FLAG,
                    visible: true,
                    cloaked: false,
                },
            ),
            (
                NORMAL_EXT_HWND,
                MockWinNode {
                    pid: EXT_PID,
                    ex_style: 0,
                    visible: true,
                    cloaked: false,
                },
            ),
        ],
    );

    assert!(!needs_topmost_raise_with(MENUBAR_HWND, &stack));
    assert!(!needs_topmost_raise_with(DOCK_HWND, &stack));

    // Fire repeated focus + minimize WinEvent bursts across multiple frames while shell_hwnd is
    // already above all non-Topmost external windows -> SetWindowPos(HWND_TOPMOST) MUST stay 0!
    let mut coalescer = TopmostReassertCoalescer::new();
    for t in [0u64, 4, 9, 14, 16, 20, 35, 52, 80] {
        coalescer.note_event(t);
        let raised =
            evaluate_coalesced_topmost_with(&mut coalescer, t, &[MENUBAR_HWND, DOCK_HWND], &stack);
        assert_eq!(raised, 0);
    }
    assert_eq!(
        stack.swp_calls(),
        0,
        "SetWindowPos(HWND_TOPMOST) call count must be strictly 0 when already above normal windows"
    );

    // Now simulate an external visible normal window climbing above DOCK_HWND + MENUBAR_HWND.
    stack.move_to_top(NORMAL_EXT_HWND);
    assert!(needs_topmost_raise_with(MENUBAR_HWND, &stack));
    assert!(needs_topmost_raise_with(DOCK_HWND, &stack));

    // Coalesce burst within < 16 ms after last eval (at t=80 -> window ends at t=96):
    // Events at t=84, 88, 92 defer until t=96 where ONE coalesced pass raises MenuBar + Dock once.
    coalescer.note_event(84);
    assert_eq!(
        evaluate_coalesced_topmost_with(&mut coalescer, 84, &[MENUBAR_HWND, DOCK_HWND], &stack),
        0
    );
    coalescer.note_event(90);
    assert_eq!(
        evaluate_coalesced_topmost_with(&mut coalescer, 90, &[MENUBAR_HWND, DOCK_HWND], &stack),
        0
    );
    assert!(coalescer.has_pending());
    assert_eq!(stack.swp_calls(), 0);

    // Frame boundary (80 + 16 = 96 ms) triggers ONE pass -> raises both overlays cleanly.
    assert_eq!(TOPMOST_REASSERT_COALESCE_MS, 16);
    let raised =
        evaluate_coalesced_topmost_with(&mut coalescer, 96, &[MENUBAR_HWND, DOCK_HWND], &stack);
    assert_eq!(raised, 2);
    assert_eq!(stack.swp_calls(), 2);

    // Subsequent calls after raising return to 0 SetWindowPos (idempotent!).
    assert!(!ensure_shell_overlay_topmost_with(MENUBAR_HWND, &stack).expect("idempotent"));
    assert!(!ensure_shell_overlay_topmost_with(DOCK_HWND, &stack).expect("idempotent"));
    assert_eq!(stack.swp_calls(), 2);
}

// ---------------------------------------------------------------------------
// 4. PointerDown Foreground Ownership Snapshot Assertions
// ---------------------------------------------------------------------------

#[test]
fn pointer_down_foreground_snapshot_survives_focus_drift_before_pointer_up_and_clears_on_drag_or_expiry() {
    let app_a_hwnd: isize = 0xA001;
    let app_b_hwnd: isize = 0xB002;
    let initial_entries = vec![
        DockAppEntry {
            app_id: "app-a".into(),
            title: "App A".into(),
            exe_path: None,
            launch_path: None,
            hwnds: vec![app_a_hwnd],
            windows: vec![DockWindowItem {
                hwnd: app_a_hwnd,
                title: "Doc A".into(),
                is_active: true,
                is_minimized: false,
            }],
            is_pinned: true,
            is_running: true,
            is_active: true,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 1,
        },
        DockAppEntry {
            app_id: "app-b".into(),
            title: "App B".into(),
            exe_path: None,
            launch_path: None,
            hwnds: vec![app_b_hwnd],
            windows: vec![DockWindowItem {
                hwnd: app_b_hwnd,
                title: "Doc B".into(),
                is_active: false,
                is_minimized: false,
            }],
            is_pinned: true,
            is_running: true,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 2,
        },
    ];
    let (rt, _guard) = build_headless_runtime("pointer_down_snap", initial_entries);

    // Scenario 1: At PointerDown (WM_LBUTTONDOWN), App A is foreground.
    let t_down = Instant::now();
    let _captured =
        rt.capture_dock_press_snapshot_with_fg(app_a_hwnd, Some("app-a".into()), t_down);

    // Before WM_LBUTTONUP, focus drifts to App B (and WindowTracker flips `is_active` to App B!).
    rt.mark_dock_app_inactive("app-a");
    rt.set_last_dock_activated_app(Some("app-b"));

    // At WM_LBUTTONUP (60 ms later), PointerUp stamps release time and click consumes snapshot.
    let t_up = t_down + Duration::from_millis(60);
    rt.mark_dock_press_released_at(t_up);
    let snap = rt
        .take_dock_press_snapshot_at(t_up + Duration::from_millis(2))
        .expect("fresh PointerDown snapshot must be available on synchronous PointerUp click");
    let (_, input) = rt
        .build_dock_click_input_with_press_snapshot("app-a", DockModifiers::default(), Some(&snap))
        .expect("dock click input");
    assert!(
        input.is_foreground_app,
        "PointerDown foreground ownership must win over mid-click focus drift"
    );
    assert_eq!(
        decide_dock_click(&input),
        DockClickAction::MinimizeForegroundApp {
            primary_hwnd: app_a_hwnd,
            all_hwnds: vec![app_a_hwnd],
        }
    );
    // Consuming the snapshot cleared the slot so a second read yields None.
    assert!(rt.take_dock_press_snapshot_at(t_up + Duration::from_millis(3)).is_none());

    // Scenario 2: Converse — at PointerDown, App B is foreground; before PointerUp, focus drifts
    // to App A. Clicking App A must still decide Activate (not Minimize).
    let t2_down = t_up + Duration::from_millis(50);
    let _ = rt.capture_dock_press_snapshot_with_fg(app_b_hwnd, Some("app-a".into()), t2_down);
    rt.set_last_dock_activated_app(Some("app-a"));
    rt.mark_dock_press_released_at(t2_down + Duration::from_millis(40));
    let snap2 = rt
        .take_dock_press_snapshot_at(t2_down + Duration::from_millis(41))
        .expect("second snapshot");
    let (_, input2) = rt
        .build_dock_click_input_with_press_snapshot(
            "app-a",
            DockModifiers::default(),
            Some(&snap2),
        )
        .expect("dock click input 2");
    assert!(!input2.is_foreground_app);
    assert!(matches!(
        decide_dock_click(&input2),
        DockClickAction::ActivateAppPreservingZOrder {
            focus_hwnd,
            ..
        } if focus_hwnd == app_a_hwnd
    ));

    // Scenario 3: Drag / cancel clears snapshot cleanly.
    let _ = rt.capture_dock_press_snapshot_with_fg(app_a_hwnd, Some("app-a".into()), t2_down);
    rt.clear_dock_press_snapshot();
    assert!(rt.take_dock_press_snapshot_at(t2_down + Duration::from_millis(10)).is_none());

    // Scenario 4: Orphaned release (released off-icon so on_click never fired) expires after
    // DOCK_PRESS_RELEASE_GRACE and never leaks into later clicks; unreleased stale snapshot
    // expires after DOCK_PRESS_SNAPSHOT_MAX_AGE.
    let _ = rt.capture_dock_press_snapshot_with_fg(app_a_hwnd, Some("app-a".into()), t2_down);
    rt.mark_dock_press_released_at(t2_down + Duration::from_millis(20));
    assert!(
        rt.take_dock_press_snapshot_at(
            t2_down + Duration::from_millis(20) + DOCK_PRESS_RELEASE_GRACE + Duration::from_millis(1)
        )
        .is_none()
    );

    let _ = rt.capture_dock_press_snapshot_with_fg(app_a_hwnd, Some("app-a".into()), t2_down);
    assert!(
        rt.take_dock_press_snapshot_at(t2_down + DOCK_PRESS_SNAPSHOT_MAX_AGE + Duration::from_secs(1))
            .is_none()
    );
}

// ---------------------------------------------------------------------------
// 5. Startup-Iconic Fallback: no cached snapshot still suppresses the OS animation
// ---------------------------------------------------------------------------

/// A window that was already `IsIconic` before `shell-app` launched has no pre-minimize
/// snapshot cached. Its first restore MUST still run under `MinAnimateSuppressor` (silent
/// `SPI_SETANIMATION` 1 -> 0 -> 1 with flags = 0) so the OS zoom-rect / half-transparent acrylic
/// first frame never leaks — 0 Genie overlay, 0 capture, exactly one single-command restore.
#[test]
fn restore_without_cached_snapshot_still_suppresses_os_min_animate_animation() {
    let icon_rect = GenieRect {
        x: 100.0,
        y: 900.0,
        w: 64.0,
        h: 64.0,
    };

    // OS `iMinAnimate == 1` and shell animations enabled (Genie path) but no snapshot.
    let mut ops = RecordingTransitionOps::new(1);
    let arm_recapture = execute_restore_transition_with(
        &mut ops,
        false,
        0x7001,
        None,
        None,
        icon_rect,
        0x9000,
        495,
    );
    assert!(
        arm_recapture,
        "delayed pre-capture must be armed so the NEXT minimize has a snapshot"
    );
    assert_eq!(ops.genie_overlay_activations, 0, "no snapshot -> no Genie overlay");
    assert_eq!(ops.thumbnail_captures, 0);
    assert_eq!(ops.layered_attr_mutations, 0);
    assert_eq!(ops.restored_hwnds, vec![0x7001], "exactly one single-command restore");
    assert_eq!(
        ops.min_animate_ops.set_calls(),
        vec![(0, 0), (1, 0)],
        "restore must be wrapped in MinAnimateSuppressor (1 -> 0 -> 1, flags = 0)"
    );
    assert_eq!(ops.min_animate_ops.current(), 1);

    // With OS `iMinAnimate == 0` the suppressor is a strict no-op.
    let mut ops0 = RecordingTransitionOps::new(0);
    execute_restore_transition_with(
        &mut ops0,
        false,
        0x7002,
        None,
        None,
        icon_rect,
        0x9000,
        495,
    );
    assert_eq!(ops0.restored_hwnds, vec![0x7002]);
    assert!(ops0.min_animate_ops.set_calls().is_empty());
    assert_eq!(ops0.min_animate_ops.current(), 0);
}
