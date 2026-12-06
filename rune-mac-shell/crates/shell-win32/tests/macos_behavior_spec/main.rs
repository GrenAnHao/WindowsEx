//! Automated Acceptance Gate: macOS Sequoia / Tahoe Behavioral & Motion Specification.
//!
//! Covers all Phase A behavioral, motion, gesture, geometry, and state-machine invariants:
//! 1. 3-tier `MotionConfig`, timing math, JSON hot-reload, and `Reduce Motion` policy.
//! 2. Pure & mock-executed Dock click FSM (Branches A/B1/B2/C/D, modifier matrix, 450ms long-press,
//!    file-drop argument quoting) with zero live Win32 window side-effects.
//! 3. Three-state window geometry separation (`usable_desktop_rect`, manual drag non-interference,
//!    and `FullscreenOverlayPeek` 2 DIP top / 4 DIP bottom strips).
//! 4. MenuBar dual-mode gestures, fixed disabled items, live `Option (Alt)` alternates, DND Clock
//!    `Alt+Click`, Tahoe mini Volume HUD hold/fade schedule, and `Alt+~` same-app window cycling.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rune::{Env, Runtime};
use shell_ui::{
    AnalyticSpring1D, BouncePolicy, DOCK_WINDOW_HEIGHT_DIP, DockCallbacks,
    DockItemState, DockState, I18nStrings, MENUBAR_HEIGHT_DIP, MenuBarCallbacks, MenuBarState,
    MenuBarTriggerKind, MenuConfirmFlashPhase, MotionConfig, PopoverCallbacks, PopoverContent,
    PopoverMenuItem, PopoverState, REDUCE_MOTION_MAX_FADE_MS, SPRING_DOCK_ENVELOPE,
    SPRING_PANEL_POP, ShellAction, ShellMotionProfile, UiLocale, build_apple_menu_items,
    build_volume_hud_tree, build_window_menu_items, compute_dock_fisheye_with_envelope,
    compute_window_resize_duration_ms as ui_compute_window_resize_duration_ms,
    compute_window_resize_duration_ms_with_motion, dock_poll, dock_slot_center_x, dock_view,
    hit_test_menubar_trigger_dip, menubar_view, popover_view, should_trigger_informational_bounce,
};
use shell_win32::{
    CycleWindowCandidate, DEFAULT_DOCK_AUTOHIDE_DELAY_MS, DEFAULT_WINDOW_RESIZE_MAX_MS,
    DEFAULT_WINDOW_RESIZE_MIN_MS, DOCK_LONG_PRESS_DRAG_TOLERANCE_DIP, DOCK_LONG_PRESS_MS,
    DOCK_PEEK_STRIP_DIP, DesktopWindowPlacement, DockClickAction, DockClickInput, DockDodgeContext,
    DockLongPressTracker, DockModifiers, DockWindowInfo, DodgeWindowCandidate,
    FullscreenOverlayPeek, FullscreenOverlayPeekInput, MENU_CLICK_VS_DRAG_THRESHOLD_MS,
    MENU_PEEK_STRIP_DIP, MenuBarGestureAction, MenuBarGestureEvent, MenuBarGestureFsm,
    MenuBarGestureState, OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX, OtherAppWindows, PEEK_HIDE_DELAY_MS,
    Result as ShellWin32Result, ScreenRectPx, WindowActionOps, WindowResizeAnimator,
    compute_usable_desktop_window_rect, compute_window_resize_duration_ms,
    compute_window_resize_duration_ms_from_rects, decide_dock_click,
    evaluate_should_dodge_maximized_windows, execute_dock_click, format_launch_file_arguments,
    is_cursor_at_bottom_wake_edge, is_cursor_at_top_wake_edge, select_next_cycle_window,
    usable_desktop_rect,
};
use windows::Win32::Foundation::RECT;

// ===========================================================================
// 1. Motion Config, Timing Math, JSON Hot-Reload & Reduce Motion
// ===========================================================================

// Spec topics are include!d so every test keeps its original
// macos_behavior_spec target name and shares the imports above.
include!("motion.rs");
include!("dock.rs");
include!("desktop.rs");
include!("menubar.rs");
include!("restore.rs");
