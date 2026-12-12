//! Multi-surface overlay controllers for `PopoverWindow` and `SpotlightWindow`.
//!
//! Provides smart monitor-clamped placement math, non-activating (`PopoverWindow`) and
//! focus-acquiring (`SpotlightWindow`) show/hide lifecycles synchronized with
//! [`crate::backdrop::HostBackdropController`], plus zero-idle-cost auto-dismiss mechanisms:
//!
//! - [`FocusDismissSubclass`] — `SetWindowSubclass` intercepting `WM_ACTIVATE` (`WA_INACTIVE`)
//!   for focus-bearing windows (`SpotlightWindow`).
//! - [`OutsideClickDismissGuard`] — async `WM_INPUT` (`RIDEV_INPUTSINK`) button watcher
//!   plus optional dedicated-thread `WH_KEYBOARD_LL` (`VK_ESCAPE` / `VK_MENU`) active strictly
//!   while a `WS_EX_NOACTIVATE` popover is visible, with 0 `WH_MOUSE_LL` pointer hooks and
//!   0% idle CPU cost.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_MENU;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HHOOK, HOOKPROC, MSG, MsgWaitForMultipleObjects, PM_NOREMOVE, PM_REMOVE,
    PeekMessageW, PostThreadMessageW, QS_ALLINPUT, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WINDOWS_HOOK_ID, WM_QUIT, WM_USER,
};

use crate::hit_test::RectPx;
use crate::{CompositorError, Result};

#[path = "popover_host/dismiss_tracker.rs"]
mod dismiss_tracker;
#[path = "popover_host/focus_dismiss.rs"]
mod focus_dismiss;
#[path = "popover_host/hook_dispatch.rs"]
mod hook_dispatch;
#[path = "popover_host/menu_drag_hit_test.rs"]
mod menu_drag_hit_test;
#[path = "popover_host/overlay_window.rs"]
mod overlay_window;
#[path = "popover_host/placement.rs"]
mod placement;
#[path = "popover_host/win_x_key.rs"]
mod win_x_key;

pub use crate::window_style::{configure_popover_window, configure_spotlight_window};
pub use dismiss_tracker::{
    OutsideClickDismissOptions, PopoverDismissAction, PopoverDismissTarget,
    PopoverDismissTracker, get_window_rect_px, local_dip_rect_to_screen_px,
    should_dismiss_outside_click, should_dismiss_outside_click_any_rect,
    should_dismiss_outside_click_rects,
};
pub use focus_dismiss::FocusDismissSubclass;
pub use menu_drag_hit_test::{
    MenuDragTarget, hit_test_menubar_and_popover_rects, hit_test_menubar_and_popover_screen_pt,
    hit_test_menubar_and_popover_with_card_px, hit_test_menubar_and_popover_with_cards_px,
};
pub use overlay_window::{
    compute_volume_hud_rect_px, hide_overlay_window, hide_volume_hud_window,
    show_popover_window, show_popover_window_with_margin, show_popover_window_with_regions,
    show_spotlight_window, show_spotlight_window_with_margin, show_volume_hud_window,
    show_volume_hud_window_with_margin,
};
pub use placement::{
    MonitorBoundsPx, POPOVER_ANCHOR_GAP_DIP, POPOVER_EDGE_MARGIN_DIP, PopoverAnchor,
    compute_popover_rect_px, compute_spotlight_rect_px, expand_card_rect_with_shadow_margin_px,
    get_primary_monitor_bounds_px,
};
pub use win_x_key::{WinXKeyDecision, WinXKeyState};

use dismiss_tracker::{OutsideHookShared, is_vk_high_bit_down};
use hook_dispatch::{
    HookThreadCtxGuard, WM_RAW_MOUSE_BUTTON, WM_SYNC_BUTTON_STATE, WM_WIN_X_TRIGGERED,
    WinXThreadCtxGuard, drain_dismiss_hook_messages, evaluate_dismiss_poll_tick,
    handle_keyboard_hook_event, handle_winx_keyboard_event, init_hook_thread_ctx,
    init_winx_hook_ctx, replace_shared_target, replace_shared_target_rects,
    sync_initial_button_release,
};
use win_x_key::inject_win_menu_mask_keyup;

#[cfg(test)]
#[allow(unused_imports)]
use std::cell::RefCell;
#[cfg(test)]
#[allow(unused_imports)]
use crate::backdrop::HostBackdropController;
#[cfg(test)]
#[allow(unused_imports)]
use crate::window_style::get_hwnd_dpi_scale;
#[cfg(test)]
#[allow(unused_imports)]
use hook_dispatch::{HookThreadContext, sync_rearm_if_needed};
#[cfg(test)]
#[allow(unused_imports)]
use windows::Win32::UI::Input::KeyboardAndMouse::VK_LWIN;
#[cfg(test)]
#[allow(unused_imports)]
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, WA_INACTIVE, WM_ACTIVATE, WM_KEYDOWN, WM_KEYUP,
};

// ---------------------------------------------------------------------------
// OutsideClickDismissGuard + Low-Level Input Hooks (`SetWindowsHookExW`)
// ---------------------------------------------------------------------------

/// On-demand low-level input hook guard that dismisses a non-activating `PopoverWindow` strictly
/// on a post-release rising-edge press outside its physical `GetWindowRect` and outside its active
/// trigger button's physical screen rect, or on `Escape`, and optionally tracks live `VK_MENU`
/// (`Alt`) transitions for alternate menu labels.
///
/// Spawned strictly while a popover is visible and immediately unhooked + joined on `Drop`,
/// incurring **0% idle hook/CPU cost** when no popover is open.
pub struct OutsideClickDismissGuard {
    thread_id: u32,
    shared: Arc<OutsideHookShared>,
    paused: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl OutsideClickDismissGuard {
    /// Installs an active async `WM_INPUT` (`RIDEV_INPUTSINK`) + `WH_KEYBOARD_LL` (`VK_ESCAPE`)
    /// dismiss guard for the popover at `popover_rect_px`, ignoring clicks inside `grace_rect_px`.
    pub fn start(
        popover_rect_px: RectPx,
        grace_rect_px: Option<RectPx>,
        on_dismiss: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        Self::start_for_target(
            PopoverDismissTarget::from_rects(popover_rect_px, grace_rect_px),
            true,
            on_dismiss,
        )
    }

    /// Installs an active async `WM_INPUT` (`RIDEV_INPUTSINK`) dismiss guard, optionally also
    /// watching `VK_ESCAPE` via `WH_KEYBOARD_LL`.
    pub fn start_with_options(
        popover_rect_px: RectPx,
        grace_rect_px: Option<RectPx>,
        dismiss_on_escape: bool,
        on_dismiss: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        Self::start_for_target(
            PopoverDismissTarget::from_rects(popover_rect_px, grace_rect_px),
            dismiss_on_escape,
            on_dismiss,
        )
    }

    /// Installs an active dismiss guard backed by live `GetWindowRect(popover_hwnd)` and
    /// `GetWindowRect(trigger_owner_hwnd)` queries and a strict [`PopoverDismissTracker`].
    pub fn start_for_target(
        target: PopoverDismissTarget,
        dismiss_on_escape: bool,
        on_dismiss: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        Self::start_with_callbacks(
            target,
            OutsideClickDismissOptions {
                dismiss_on_escape,
                initially_paused: false,
                on_alt_changed: None,
            },
            on_dismiss,
        )
    }

    /// Installs an active dismiss guard with full [`OutsideClickDismissOptions`], including live
    /// `VK_MENU` (`Alt`) change notifications while `PopoverWindow` is open.
    pub fn start_with_callbacks(
        target: PopoverDismissTarget,
        options: OutsideClickDismissOptions,
        on_dismiss: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        // Sample live high-bit (`0x8000`) states synchronously on open BEFORE spawning the hook
        // thread so fast opening presses are captured accurately.
        let initial_tracker = PopoverDismissTracker::from_live_buttons();
        let initial_alt = is_vk_high_bit_down(VK_MENU);
        let paused = Arc::new(AtomicBool::new(options.initially_paused));

        let shared = Arc::new(OutsideHookShared {
            target: RwLock::new(target),
            dismissed: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            alt_down: AtomicBool::new(initial_alt),
            paused: Arc::clone(&paused),
            rearm_generation: AtomicUsize::new(0),
            rearm_left_down: AtomicBool::new(false),
            rearm_right_down: AtomicBool::new(false),
            pending_raw_buttons: Mutex::new(VecDeque::new()),
        });
        let thread_shared = Arc::clone(&shared);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32>>(1);

        let join_handle = thread::Builder::new()
            .name("shell-popover-dismiss-hook".to_string())
            .spawn(move || {
                run_dismiss_hook_thread(
                    thread_shared,
                    initial_tracker,
                    initial_alt,
                    options,
                    on_dismiss,
                    ready_tx,
                );
            })
            .map_err(|e| {
                CompositorError::win32("spawn(OutsideClickDismissGuard)", e.to_string())
            })?;

        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                shared,
                paused,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(CompositorError::win32(
                    "OutsideClickDismissGuard",
                    "hook thread exited before initialization completed",
                ))
            }
        }
    }

    /// Returns `true` if `VK_MENU` (`Alt`) is currently held down as observed by the guard.
    pub fn is_alt_down(&self) -> bool {
        self.shared.alt_down.load(Ordering::Acquire)
    }

    /// Atomically updates the active popover and optional grace rectangles without reinstalling
    /// the hook (e.g., when a popover dynamically resizes while open).
    pub fn update_rects(&self, popover_rect_px: RectPx, grace_rect_px: Option<RectPx>) {
        replace_shared_target_rects(&self.shared, popover_rect_px, grace_rect_px);
    }

    /// Atomically replaces the full [`PopoverDismissTarget`] without reinstalling the hook.
    pub fn update_target(&self, target: PopoverDismissTarget) {
        replace_shared_target(&self.shared, target);
    }

    /// Returns `true` if an outside click or `Escape` key press has already triggered dismissal.
    pub fn is_dismissed(&self) -> bool {
        self.shared.dismissed.load(Ordering::Acquire)
    }

    /// Pauses or resumes outside-click trigger checks (e.g. during active slider or menu drag).
    ///
    /// When unpausing (`true -> false`), samples live mouse-button state and re-arms
    /// [`PopoverDismissTracker`] so a button held during drag and released outside never misfires
    /// a stale outside dismiss.
    pub fn set_paused(&self, paused: bool) {
        if paused {
            self.paused.store(true, Ordering::Release);
            return;
        }
        if self.paused.load(Ordering::Acquire) {
            self.shared.request_rearm();
            if self.paused.swap(false, Ordering::AcqRel) {
                // SAFETY: `self.thread_id` had its message queue initialized via
                // `PeekMessageW` before `start_with_callbacks()` returned.
                unsafe {
                    let _ = PostThreadMessageW(
                        self.thread_id,
                        WM_SYNC_BUTTON_STATE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }

    /// Returns `true` if outside-click trigger checks are currently paused.
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }
}

impl Drop for OutsideClickDismissGuard {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Release);
        // SAFETY: `self.thread_id` had its message queue initialized via `PeekMessageW` before
        // `start()` returned.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(handle) = self.join_handle.take()
            && handle.thread().id() != thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

/// RAII guard for a Win32 hook handle (`HHOOK`) that unconditionally unhooks on drop.
struct OwnedHook(HHOOK);

impl OwnedHook {
    /// Installs a Win32 hook via `SetWindowsHookExW` and owns its handle until drop.
    unsafe fn install(
        id_hook: WINDOWS_HOOK_ID,
        lpfn: HOOKPROC,
        context: &'static str,
    ) -> Result<Self> {
        // SAFETY: Caller supplies a valid Win32 hook ID and matching callback procedure.
        unsafe { SetWindowsHookExW(id_hook, lpfn, None, 0) }
            .map(Self)
            .map_err(|err| CompositorError::win32(context, err.to_string()))
    }
}

impl Drop for OwnedHook {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was installed on this thread via `SetWindowsHookExW` and is
            // unhooked exactly once here.
            unsafe {
                let _ = UnhookWindowsHookEx(self.0);
            }
        }
    }
}

fn run_dismiss_hook_thread(
    shared: Arc<OutsideHookShared>,
    initial_tracker: PopoverDismissTracker,
    initial_alt: bool,
    options: OutsideClickDismissOptions,
    on_dismiss: Arc<dyn Fn() + Send + Sync>,
    ready_tx: mpsc::SyncSender<Result<u32>>,
) {
    // SAFETY: Win32 thread-local message pump and low-level hook installation/teardown.
    unsafe {
        let thread_id = GetCurrentThreadId();
        // Force creation of this thread's Win32 message queue before exposing `thread_id`.
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);

        let install_key_hook = options.dismiss_on_escape || options.on_alt_changed.is_some();
        init_hook_thread_ctx(thread_id, &shared, initial_tracker, options.dismiss_on_escape);
        // Declared before hooks so drop order is strictly `_key_hook` -> `_mouse_hook` ->
        // `_ctx_guard`, guaranteeing zero leaks and zero callbacks against a cleared context.
        let _ctx_guard = HookThreadCtxGuard;

        let shared_cb = Arc::clone(&shared);
        let _raw_mouse_sub = crate::raw_mouse_hub::subscribe_raw_mouse_buttons(Arc::new(
            move |btn_flags, pt| {
                if !shared_cb.stopped.load(Ordering::Acquire)
                    && !shared_cb.dismissed.load(Ordering::Acquire)
                {
                    if let Ok(mut q) = shared_cb.pending_raw_buttons.lock() {
                        q.push_back((btn_flags, pt));
                    }
                    let _ = PostThreadMessageW(
                        thread_id,
                        WM_RAW_MOUSE_BUTTON,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            },
        ));

        let _key_hook: Option<OwnedHook> = if install_key_hook {
            match OwnedHook::install(
                WH_KEYBOARD_LL,
                Some(low_level_keyboard_proc),
                "SetWindowsHookExW(WH_KEYBOARD_LL)",
            ) {
                Ok(hook) => Some(hook),
                Err(err) => {
                    drop(_raw_mouse_sub);
                    drop(_ctx_guard);
                    let _ = ready_tx.send(Err(err));
                    return;
                }
            }
        } else {
            None
        };

        if ready_tx.send(Ok(thread_id)).is_err() {
            return;
        }

        sync_initial_button_release();

        let (cb_tx, cb_rx) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
        let cb_worker = thread::Builder::new()
            .name("shell-compositor-dismiss-cb".to_string())
            .spawn(move || {
                for job in cb_rx {
                    let _ = catch_unwind(AssertUnwindSafe(job));
                }
            })
            .ok();

        let mut fired_callback = false;
        let mut quit = false;
        let mut last_alt = initial_alt;

        while !quit && !shared.stopped.load(Ordering::Acquire) {
            let wait_ms = if install_key_hook { 120 } else { 16 };
            let _ = MsgWaitForMultipleObjects(None, false, wait_ms, QS_ALLINPUT);
            drain_dismiss_hook_messages(
                &mut msg,
                &shared,
                &options,
                &on_dismiss,
                &cb_tx,
                &mut fired_callback,
                &mut quit,
                &mut last_alt,
            );

            if quit || fired_callback || shared.stopped.load(Ordering::Acquire) {
                continue;
            }

            if evaluate_dismiss_poll_tick(&shared, &options, &cb_tx, &mut last_alt) {
                fired_callback = true;
                let cb = Arc::clone(&on_dismiss);
                if cb_tx.send(Box::new(move || cb())).is_err() {
                    let _ = catch_unwind(AssertUnwindSafe(|| on_dismiss()));
                }
            }
        }
        drop(cb_tx);
        drop(_key_hook);
        drop(_raw_mouse_sub);
        if let Some(handle) = cb_worker {
            let _ = handle.join();
        }
    }
}

unsafe extern "system" fn low_level_keyboard_proc(
    ncode: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if ncode >= 0 && lparam.0 != 0 {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            handle_keyboard_hook_event(wparam, lparam);
        }));
    }
    // SAFETY: Always pass through immediately so system keyboard input never lags.
    unsafe { CallNextHookEx(None, ncode, wparam, lparam) }
}

// ---------------------------------------------------------------------------
// Win+X Quick Link Hotkey Interceptor (`WH_KEYBOARD_LL`)
// ---------------------------------------------------------------------------

/// Global low-level keyboard hook taking over Windows `Win+X` (which `explorer.exe` reserves via
/// `RegisterHotKey` at session logon) and invoking `on_trigger` on a dedicated non-blocking worker.
pub struct WinXHotkeyGuard {
    thread_id: u32,
    stopped: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl WinXHotkeyGuard {
    /// Installs the `WH_KEYBOARD_LL` `Win+X` interceptor thread and invokes `on_trigger` whenever
    /// physical `Win+X` is pressed cleanly.
    pub fn start(on_trigger: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        let stopped = Arc::new(AtomicBool::new(false));
        let thread_stopped = Arc::clone(&stopped);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32>>(1);

        let join_handle = thread::Builder::new()
            .name("shell-compositor-winx-hook".to_string())
            .spawn(move || run_winx_hook_thread(thread_stopped, on_trigger, ready_tx))
            .map_err(|e| CompositorError::win32("spawn(WinXHotkeyGuard)", e.to_string()))?;

        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                stopped,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(CompositorError::win32(
                    "WinXHotkeyGuard",
                    "Win+X hook thread exited before initialization completed",
                ))
            }
        }
    }
}

impl Drop for WinXHotkeyGuard {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        // SAFETY: `self.thread_id` had its Win32 message queue initialized via `PeekMessageW`.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(handle) = self.join_handle.take()
            && handle.thread().id() != thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

fn run_winx_hook_thread(
    stopped: Arc<AtomicBool>,
    on_trigger: Arc<dyn Fn() + Send + Sync>,
    ready_tx: mpsc::SyncSender<Result<u32>>,
) {
    // SAFETY: Win32 thread-local message pump + `WH_KEYBOARD_LL` installation/teardown.
    unsafe {
        let thread_id = GetCurrentThreadId();
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);

        init_winx_hook_ctx(thread_id, &stopped);
        let _ctx_guard = WinXThreadCtxGuard;

        let _key_hook = match OwnedHook::install(
            WH_KEYBOARD_LL,
            Some(win_x_keyboard_proc),
            "SetWindowsHookExW(WH_KEYBOARD_LL, WinX)",
        ) {
            Ok(hook) => hook,
            Err(err) => {
                drop(_ctx_guard);
                let _ = ready_tx.send(Err(err));
                return;
            }
        };

        if ready_tx.send(Ok(thread_id)).is_err() {
            return;
        }

        let (cb_tx, cb_rx) = mpsc::channel::<Arc<dyn Fn() + Send + Sync>>();
        let cb_worker = thread::Builder::new()
            .name("shell-compositor-winx-cb".to_string())
            .spawn(move || {
                for cb in cb_rx {
                    let _ = catch_unwind(AssertUnwindSafe(|| cb()));
                }
            })
            .ok();

        while !stopped.load(Ordering::Acquire) {
            let _ = MsgWaitForMultipleObjects(None, false, u32::MAX, QS_ALLINPUT);
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    drop(cb_tx);
                    drop(_key_hook);
                    if let Some(handle) = cb_worker {
                        let _ = handle.join();
                    }
                    return;
                }
                if msg.message == WM_WIN_X_TRIGGERED && !stopped.load(Ordering::Acquire) {
                    inject_win_menu_mask_keyup();
                    if cb_tx.send(Arc::clone(&on_trigger)).is_err() {
                        let _ = catch_unwind(AssertUnwindSafe(|| on_trigger()));
                    }
                }
            }
        }
        drop(cb_tx);
        drop(_key_hook);
        if let Some(handle) = cb_worker {
            let _ = handle.join();
        }
    }
}

unsafe extern "system" fn win_x_keyboard_proc(
    ncode: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let swallow = ncode >= 0
        && lparam.0 != 0
        && catch_unwind(AssertUnwindSafe(|| handle_winx_keyboard_event(wparam, lparam)))
            .unwrap_or(false);
    if swallow {
        return LRESULT(1);
    }
    // SAFETY: Pass through every non-Win+X event immediately.
    unsafe { CallNextHookEx(None, ncode, wparam, lparam) }
}

#[cfg(test)]
mod tests;
