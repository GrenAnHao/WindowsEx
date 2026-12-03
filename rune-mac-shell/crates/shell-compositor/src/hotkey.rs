//! Global and window-scoped Win32 hotkey registration helpers.
//!
//! Provides RAII guards for registering system hotkeys such as macOS-style same-app window
//! cycling (`Alt + ~` / `VK_OEM_3`, `MOD_ALT`) and cleanly unregistering them on `Drop`.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_OEM_3,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, PeekMessageW, PM_NOREMOVE, PostThreadMessageW,
    TranslateMessage, WM_HOTKEY, WM_QUIT, WM_USER,
};

use crate::window_style::validate_hwnd;
use crate::{CompositorError, Result};

/// Default hotkey ID for same-app window cycling (`Alt + ~`).
pub const WINDOW_CYCLE_HOTKEY_ID: i32 = 0x5743;

/// Human-readable label for [`CompositorHotkeySpec::alt_tilde`].
pub const WINDOW_CYCLE_HOTKEY_LABEL: &str = "Alt+~";

/// Win32 virtual-key code for US `` ` `` / `~` (`VK_OEM_3`, `0xC0`).
pub const VK_OEM_3_U32: u32 = VK_OEM_3.0 as u32;

/// Win32 `MOD_ALT` modifier flag (`0x0001`).
pub const HOTKEY_MOD_ALT: u32 = MOD_ALT.0;

/// Win32 `MOD_CONTROL` modifier flag (`0x0002`).
pub const HOTKEY_MOD_CONTROL: u32 = MOD_CONTROL.0;

/// Win32 `MOD_SHIFT` modifier flag (`0x0004`).
pub const HOTKEY_MOD_SHIFT: u32 = MOD_SHIFT.0;

/// Win32 `MOD_WIN` modifier flag (`0x0008`).
pub const HOTKEY_MOD_WIN: u32 = MOD_WIN.0;

/// Win32 `MOD_NOREPEAT` modifier flag (`0x4000`).
pub const HOTKEY_MOD_NOREPEAT: u32 = MOD_NOREPEAT.0;

/// Win32 `RegisterHotKey` specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompositorHotkeySpec {
    pub id: i32,
    pub modifiers: u32,
    pub vk: u32,
    pub label: &'static str,
}

impl CompositorHotkeySpec {
    /// Creates a custom [`CompositorHotkeySpec`].
    #[inline]
    pub const fn new(id: i32, modifiers: u32, vk: u32, label: &'static str) -> Self {
        Self {
            id,
            modifiers,
            vk,
            label,
        }
    }

    /// Returns the macOS-equivalent same-app window-cycling hotkey specification
    /// (`Alt + ~`, `MOD_ALT` + `VK_OEM_3`).
    #[inline]
    pub const fn alt_tilde(id: i32) -> Self {
        Self {
            id,
            modifiers: HOTKEY_MOD_ALT,
            vk: VK_OEM_3_U32,
            label: WINDOW_CYCLE_HOTKEY_LABEL,
        }
    }

    /// Enables or disables `MOD_NOREPEAT` on this hotkey specification.
    #[inline]
    pub const fn with_norepeat(mut self, norepeat: bool) -> Self {
        if norepeat {
            self.modifiers |= HOTKEY_MOD_NOREPEAT;
        } else {
            self.modifiers &= !HOTKEY_MOD_NOREPEAT;
        }
        self
    }

    /// Converts the modifier mask to `windows`'s strongly-typed [`HOT_KEY_MODIFIERS`].
    #[inline]
    pub const fn win32_modifiers(self) -> HOT_KEY_MODIFIERS {
        HOT_KEY_MODIFIERS(self.modifiers)
    }
}

/// RAII guard for a hotkey registered directly onto an existing window (`HWND`).
///
/// Automatically calls `UnregisterHotKey` on `Drop`.
pub struct WindowHotkeyGuard {
    hwnd: HWND,
    spec: CompositorHotkeySpec,
    registered: bool,
}

// SAFETY: `WindowHotkeyGuard` only holds an `HWND` value and `CompositorHotkeySpec`;
// `UnregisterHotKey` is safe to call on teardown for the registered `(hwnd, id)` pair.
unsafe impl Send for WindowHotkeyGuard {}

impl WindowHotkeyGuard {
    /// Registers `spec` against `hwnd` and returns an RAII guard that unregisters it on `Drop`.
    pub fn register(hwnd: isize, spec: CompositorHotkeySpec) -> Result<Self> {
        let hwnd_win = validate_hwnd(hwnd)?;
        // SAFETY: `hwnd_win` passed `IsWindow` validation.
        unsafe {
            RegisterHotKey(Some(hwnd_win), spec.id, spec.win32_modifiers(), spec.vk).map_err(
                |e| {
                    CompositorError::win32(
                        "RegisterHotKey(WindowHotkeyGuard)",
                        format!("{} (id={}): {e}", spec.label, spec.id),
                    )
                },
            )?;
        }
        Ok(Self {
            hwnd: hwnd_win,
            spec,
            registered: true,
        })
    }

    /// Registers `Alt + ~` ([`CompositorHotkeySpec::alt_tilde`] with [`WINDOW_CYCLE_HOTKEY_ID`])
    /// onto `hwnd`.
    pub fn register_alt_tilde(hwnd: isize) -> Result<Self> {
        Self::register(hwnd, CompositorHotkeySpec::alt_tilde(WINDOW_CYCLE_HOTKEY_ID))
    }

    /// Returns the raw `HWND` as `isize`.
    pub fn hwnd(&self) -> isize {
        self.hwnd.0 as isize
    }

    /// Returns the registered [`CompositorHotkeySpec`].
    pub const fn spec(&self) -> CompositorHotkeySpec {
        self.spec
    }
}

impl Drop for WindowHotkeyGuard {
    fn drop(&mut self) {
        if self.registered {
            self.registered = false;
            // SAFETY: Best-effort cleanup; if `hwnd` was already destroyed, Windows cleans up
            // window-bound hotkeys and `UnregisterHotKey` harmlessly returns an error.
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), self.spec.id);
            }
        }
    }
}

/// Background-thread Win32 `WM_HOTKEY` listener supporting one or more [`CompositorHotkeySpec`]
/// registrations (including `Alt + ~` / `VK_OEM_3`), cleanly unregistering every registered hotkey
/// when dropped.
pub struct GlobalHotkeyGuard {
    thread_id: Arc<AtomicU32>,
    stopped: Arc<AtomicBool>,
    registered_ids: Vec<i32>,
    failed_specs: Vec<(CompositorHotkeySpec, String)>,
    join_handle: Option<JoinHandle<()>>,
}

impl GlobalHotkeyGuard {
    /// Starts a dedicated Win32 message-pump thread registering all `specs` via `RegisterHotKey`.
    ///
    /// Resilient by default: if one hotkey is already held by another application, the remaining
    /// hotkeys still register and the failure is recorded in [`Self::failed_specs`]. Call
    /// [`Self::start_strict`] to fail if any spec fails to register.
    pub fn start(
        specs: Vec<CompositorHotkeySpec>,
        on_hotkey: Arc<dyn Fn(i32) + Send + Sync>,
    ) -> Result<Self> {
        Self::start_inner(specs, false, on_hotkey)
    }

    /// Starts a dedicated Win32 message-pump thread requiring every spec in `specs` to register
    /// successfully. If any registration fails, previously registered specs are immediately
    /// unregistered and an error is returned.
    pub fn start_strict(
        specs: Vec<CompositorHotkeySpec>,
        on_hotkey: Arc<dyn Fn(i32) + Send + Sync>,
    ) -> Result<Self> {
        Self::start_inner(specs, true, on_hotkey)
    }

    /// Convenience helper registering `Alt + ~` (`VK_OEM_3`, `MOD_ALT`) on [`WINDOW_CYCLE_HOTKEY_ID`].
    pub fn start_alt_tilde(on_cycle: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        Self::start(
            vec![CompositorHotkeySpec::alt_tilde(WINDOW_CYCLE_HOTKEY_ID)],
            Arc::new(move |id| {
                if id == WINDOW_CYCLE_HOTKEY_ID {
                    on_cycle();
                }
            }),
        )
    }

    fn start_inner(
        specs: Vec<CompositorHotkeySpec>,
        strict: bool,
        on_hotkey: Arc<dyn Fn(i32) + Send + Sync>,
    ) -> Result<Self> {
        struct StartupReport {
            registered_ids: Vec<i32>,
            failed_specs: Vec<(CompositorHotkeySpec, String)>,
        }

        let (tx, rx) = mpsc::sync_channel::<Result<StartupReport>>(1);
        let thread_id = Arc::new(AtomicU32::new(0));
        let stopped = Arc::new(AtomicBool::new(false));

        let tid_clone = Arc::clone(&thread_id);
        let stopped_clone = Arc::clone(&stopped);

        let join_handle = thread::Builder::new()
            .name("shell-compositor-hotkeys".to_string())
            .spawn(move || {
                // SAFETY: Win32 thread message queue initialization and `RegisterHotKey` loop.
                unsafe {
                    let tid = GetCurrentThreadId();
                    let mut msg = MSG::default();
                    let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
                    tid_clone.store(tid, Ordering::Release);

                    let mut registered_ids = Vec::with_capacity(specs.len());
                    let mut failed_specs = Vec::new();

                    for spec in specs {
                        match RegisterHotKey(None, spec.id, spec.win32_modifiers(), spec.vk) {
                            Ok(()) => registered_ids.push(spec.id),
                            Err(err) => {
                                let detail = err.to_string();
                                if strict {
                                    for id in registered_ids {
                                        let _ = UnregisterHotKey(None, id);
                                    }
                                    let _ = tx.send(Err(CompositorError::win32(
                                        "RegisterHotKey(GlobalHotkeyGuard)",
                                        format!("{} (id={}): {detail}", spec.label, spec.id),
                                    )));
                                    return;
                                }
                                failed_specs.push((spec, detail));
                            }
                        }
                    }

                    let report = StartupReport {
                        registered_ids: registered_ids.clone(),
                        failed_specs,
                    };
                    if tx.send(Ok(report)).is_err() {
                        for id in registered_ids {
                            let _ = UnregisterHotKey(None, id);
                        }
                        return;
                    }

                    while !stopped_clone.load(Ordering::Acquire)
                        && GetMessageW(&mut msg, None, 0, 0).as_bool()
                    {
                        if msg.message == WM_QUIT || stopped_clone.load(Ordering::Acquire) {
                            break;
                        }
                        if msg.message == WM_HOTKEY {
                            on_hotkey(msg.wParam.0 as i32);
                            continue;
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }

                    for id in registered_ids {
                        let _ = UnregisterHotKey(None, id);
                    }
                }
            })
            .map_err(|e| CompositorError::win32("spawn(GlobalHotkeyGuard)", e.to_string()))?;

        match rx.recv() {
            Ok(Ok(report)) => Ok(Self {
                thread_id,
                stopped,
                registered_ids: report.registered_ids,
                failed_specs: report.failed_specs,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(CompositorError::win32(
                    "GlobalHotkeyGuard",
                    "hotkey thread terminated before startup",
                ))
            }
        }
    }

    /// Returns `true` if `hotkey_id` was successfully registered.
    pub fn is_registered(&self, hotkey_id: i32) -> bool {
        self.registered_ids.contains(&hotkey_id)
    }

    /// Returns all successfully registered hotkey IDs.
    pub fn registered_ids(&self) -> &[i32] {
        &self.registered_ids
    }

    /// Returns any hotkey specs that failed to register (non-strict mode).
    pub fn failed_specs(&self) -> &[(CompositorHotkeySpec, String)] {
        &self.failed_specs
    }
}

impl Drop for GlobalHotkeyGuard {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            // SAFETY: Thread queue was initialized before `start_inner` returned.
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.join_handle.take()
            && handle.thread().id() != thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn alt_tilde_spec_matches_vk_oem_3_and_mod_alt() {
        let spec = CompositorHotkeySpec::alt_tilde(WINDOW_CYCLE_HOTKEY_ID);
        assert_eq!(spec.id, WINDOW_CYCLE_HOTKEY_ID);
        assert_eq!(spec.modifiers, HOTKEY_MOD_ALT);
        assert_eq!(spec.vk, 0xC0); // VK_OEM_3
        assert_eq!(spec.label, "Alt+~");
        assert_eq!(spec.win32_modifiers(), MOD_ALT);

        let norepeat = spec.with_norepeat(true);
        assert_eq!(norepeat.modifiers, HOTKEY_MOD_ALT | HOTKEY_MOD_NOREPEAT);
        assert_eq!(norepeat.with_norepeat(false).modifiers, HOTKEY_MOD_ALT);
    }

    #[test]
    fn global_hotkey_guard_registers_and_unregisters_cleanly_on_drop() {
        use windows::Win32::UI::Input::KeyboardAndMouse::VK_F23;

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = Arc::clone(&hits);
        let spec = CompositorHotkeySpec::new(
            0x5453,
            HOTKEY_MOD_ALT | HOTKEY_MOD_CONTROL | HOTKEY_MOD_SHIFT,
            VK_F23.0 as u32,
            "Ctrl+Alt+Shift+F23",
        );

        let guard = GlobalHotkeyGuard::start_strict(
            vec![spec],
            Arc::new(move |_| {
                hits_cb.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .expect("register test hotkey");
        assert!(guard.is_registered(0x5453));
        assert_eq!(guard.registered_ids(), &[0x5453]);

        // Simulate WM_HOTKEY delivery directly to the thread's queue to verify callback dispatch.
        let tid = guard.thread_id.load(Ordering::Acquire);
        assert_ne!(tid, 0);
        unsafe {
            PostThreadMessageW(tid, WM_HOTKEY, WPARAM(0x5453), LPARAM(0)).expect("WM_HOTKEY post");
        }
        for _ in 0..50 {
            if hits.load(Ordering::Relaxed) >= 1 {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(hits.load(Ordering::Relaxed), 1);

        // Drop must unregister cleanly so immediately re-registering the exact same spec succeeds.
        drop(guard);
        let guard2 = GlobalHotkeyGuard::start_strict(vec![spec], Arc::new(|_| {}))
            .expect("re-register after drop must succeed");
        assert!(guard2.is_registered(0x5453));
        drop(guard2);
    }

    #[test]
    fn window_hotkey_guard_registers_on_live_hwnd_and_unregisters_on_drop() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::Input::KeyboardAndMouse::VK_F24;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows_core::w;

        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("shell-compositor-test-hotkey"),
                WS_POPUP,
                0,
                0,
                64,
                64,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("CreateWindowExW")
        };

        let spec = CompositorHotkeySpec::new(
            0x5454,
            HOTKEY_MOD_ALT | HOTKEY_MOD_CONTROL | HOTKEY_MOD_SHIFT,
            VK_F24.0 as u32,
            "Ctrl+Alt+Shift+F24",
        );

        let guard = WindowHotkeyGuard::register(hwnd.0 as isize, spec).expect("WindowHotkeyGuard");
        assert_eq!(guard.hwnd(), hwnd.0 as isize);
        assert_eq!(guard.spec(), spec);
        drop(guard);

        // Re-registering immediately verifies Drop called UnregisterHotKey.
        let guard2 =
            WindowHotkeyGuard::register(hwnd.0 as isize, spec).expect("re-register after drop");
        drop(guard2);

        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
