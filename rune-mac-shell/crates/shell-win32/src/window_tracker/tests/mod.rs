//! `window_tracker` unit tests, split by responsibility.
//!
//! The topic files are `include!`d so every test shares this module's imports and keeps its
//! original `window_tracker::tests::*` path; moving a test between files never renames it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_OBJECT_CLOAKED,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, GetMessageW, HSHELL_REDRAW,
    HSHELL_WINDOWACTIVATED, IsWindow, IsWindowVisible, KillTimer, MSG, PostMessageW,
    PostQuitMessage, RegisterClassExW, ShowWindow, TranslateMessage, WM_CLOSE, WM_PAINT, WM_USER,
    WNDCLASSEXW, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE, WS_POPUP,
};
use windows::core::w;

use crate::ComGuard;
use crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK as LIVE_TRACKER_TEST_LOCK;

use super::actions::is_uwp_frame_host_process;
use super::events::{
    GEOMETRY_COALESCE_MS, GEOMETRY_TIMER_ID, GeometryCoalescer, HSHELL_RUDEAPPACTIVATED,
    REFRESH_TIMER_ID, TrackerMutableState, TrackerWindowState, WM_TRACKER_GEOMETRY,
    WM_TRACKER_SHELL_CHANGE, WM_TRACKER_WINEVENT, is_geometry_win_event, is_lifecycle_win_event,
    needs_liveness_rescan, record_geometry_rect_change, should_ignore_win_event_window,
    store_tracker_state, tracker_hwnd_slot, tracker_wnd_proc,
};
use super::*;

include!("actions_tests.rs");
include!("filter_tests.rs");
include!("fullscreen_tests.rs");
include!("geometry_tests.rs");
include!("identity_tests.rs");
include!("lifecycle_tests.rs");
include!("merge_tests.rs");
include!("system_status_tests.rs");
