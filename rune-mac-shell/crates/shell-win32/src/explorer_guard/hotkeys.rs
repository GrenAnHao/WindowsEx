use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, GetCurrentThreadId, INFINITE, OpenEventW,
    ReleaseMutex, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
    TranslateMessage, WM_HOTKEY, WM_QUIT,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::raii::OwnedHandle;
use crate::{Result, ShellWin32Error};

use super::workarea::emergency_restore_all;

/// Default hotkey ID for `Ctrl + Alt + Shift + Q`.
pub const ESCAPE_HOTKEY_ID: i32 = 0x5151;
/// Virtual-key code `'Q'` for the global escape hotkey.
pub const ESCAPE_HOTKEY_VK: u32 = b'Q' as u32;
/// Default hotkey ID for the Spotlight launcher (`Alt + Space` / `--launcher-hotkey`).
pub const SPOTLIGHT_HOTKEY_ID: i32 = 0x5152;
/// Virtual-key code `VK_SPACE` (`0x20`).
pub const SPOTLIGHT_DEFAULT_VK: u32 = 0x20;


/// Registers the global emergency escape hotkey **`Ctrl + Alt + Shift + Q`** on `hwnd`.
///
/// Pass `hwnd = 0` to register on the calling thread's message queue (`WM_HOTKEY`).
pub fn register_escape_hotkey(hwnd: isize, id: i32) -> Result<()> {
    let target = if hwnd == 0 {
        None
    } else {
        Some(HWND(hwnd as *mut c_void))
    };
    let mods: HOT_KEY_MODIFIERS = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
    unsafe { RegisterHotKey(target, id, mods, ESCAPE_HOTKEY_VK) }
        .map_err(|e| ShellWin32Error::win32("RegisterHotKey(Ctrl+Alt+Shift+Q)", e))
}

/// Unregisters a previously registered escape hotkey.
pub fn unregister_escape_hotkey(hwnd: isize, id: i32) {
    let target = if hwnd == 0 {
        None
    } else {
        Some(HWND(hwnd as *mut c_void))
    };
    unsafe {
        let _ = UnregisterHotKey(target, id);
    }
}

/// Background listener for the global **`Ctrl + Alt + Shift + Q`** emergency escape hotkey.
///
/// On hotkey press, immediately calls [`emergency_restore_all()`], marks
/// [`Self::is_triggered()`] as `true`, and invokes the caller's callback.
pub struct EscapeHotkeyListener {
    thread_id: Arc<AtomicU32>,
    triggered: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl EscapeHotkeyListener {
    /// Starts a background Win32 message-loop thread listening for `Ctrl + Alt + Shift + Q`.
    pub fn start<F>(on_trigger: F) -> Result<Self>
    where
        F: FnOnce() + Send + 'static,
    {
        let (tx, rx) = mpsc::sync_channel::<Result<u32>>(1);
        let thread_id = Arc::new(AtomicU32::new(0));
        let triggered = Arc::new(AtomicBool::new(false));

        let tid_clone = Arc::clone(&thread_id);
        let trig_clone = Arc::clone(&triggered);

        let join_handle = thread::Builder::new()
            .name("shell-win32-escape-hotkey".into())
            .spawn(move || {
                struct TidClearGuard(Arc<AtomicU32>);
                impl Drop for TidClearGuard {
                    fn drop(&mut self) {
                        self.0.store(0, Ordering::Release);
                    }
                }
                let mut msg = MSG::default();
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                }
                let tid = unsafe { GetCurrentThreadId() };
                tid_clone.store(tid, Ordering::Release);
                let _tid_guard = TidClearGuard(tid_clone);

                if let Err(err) = register_escape_hotkey(0, ESCAPE_HOTKEY_ID) {
                    let _ = tx.send(Err(err));
                    return;
                }
                let _ = tx.send(Ok(tid));

                let mut callback = Some(on_trigger);
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                        if msg.message == WM_HOTKEY && msg.wParam == WPARAM(ESCAPE_HOTKEY_ID as usize)
                        {
                            emergency_restore_all();
                            trig_clone.store(true, Ordering::Release);
                            if let Some(cb) = callback.take() {
                                cb();
                            }
                            break;
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                unregister_escape_hotkey(0, ESCAPE_HOTKEY_ID);
            })
            .map_err(|e| ShellWin32Error::InvalidState(format!("spawn hotkey thread: {e}")))?;

        match rx.recv() {
            Ok(Ok(_tid)) => Ok(Self {
                thread_id,
                triggered,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(ShellWin32Error::InvalidState(
                    "escape hotkey thread terminated before startup".into(),
                ))
            }
        }
    }

    /// Returns `true` if `Ctrl + Alt + Shift + Q` has been triggered.
    pub fn is_triggered(&self) -> bool {
        self.triggered.load(Ordering::Acquire)
    }
}

impl Drop for EscapeHotkeyListener {
    fn drop(&mut self) {
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

/// Parsed Win32 global hotkey specification (e.g. `"Alt+Space"`, `"Ctrl+Alt+Space"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeySpec {
    /// Win32 `HOT_KEY_MODIFIERS` bitmask (`MOD_ALT`, `MOD_CONTROL`, `MOD_SHIFT`, `MOD_WIN`).
    pub modifiers: u32,
    /// Win32 Virtual-Key code (`VK_*`).
    pub vk: u32,
    /// Normalized display label (e.g. `"Alt+Space"`).
    pub label: String,
}

impl HotkeySpec {
    /// Default Spotlight launcher hotkey (`Alt + Space`).
    pub fn default_spotlight() -> Self {
        Self {
            modifiers: MOD_ALT.0,
            vk: SPOTLIGHT_DEFAULT_VK,
            label: "Alt+Space".into(),
        }
    }

    /// Returns Win32 `HOT_KEY_MODIFIERS` including `MOD_NOREPEAT`.
    pub fn win32_modifiers(&self) -> HOT_KEY_MODIFIERS {
        HOT_KEY_MODIFIERS(self.modifiers) | MOD_NOREPEAT
    }
}

/// Parses a human-readable hotkey string such as `"Alt+Space"`, `"Ctrl+Space"`,
/// `"Ctrl+Alt+Space"`, or `"Ctrl+Shift+K"` into a [`HotkeySpec`].
pub fn parse_hotkey_spec(spec: &str) -> Result<HotkeySpec> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(ShellWin32Error::InvalidState(
            "hotkey specification cannot be empty".into(),
        ));
    }

    let mut mods: u32 = 0;
    let mut vk: Option<(u32, String)> = None;
    let mut mod_labels: Vec<&'static str> = Vec::new();

    for raw_token in trimmed.split('+') {
        let token = raw_token.trim();
        if token.is_empty() {
            return Err(ShellWin32Error::InvalidState(format!(
                "empty token in hotkey spec '{spec}'"
            )));
        }
        match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => {
                if (mods & MOD_CONTROL.0) == 0 {
                    mods |= MOD_CONTROL.0;
                    mod_labels.push("Ctrl");
                }
            }
            "alt" | "option" => {
                if (mods & MOD_ALT.0) == 0 {
                    mods |= MOD_ALT.0;
                    mod_labels.push("Alt");
                }
            }
            "shift" => {
                if (mods & MOD_SHIFT.0) == 0 {
                    mods |= MOD_SHIFT.0;
                    mod_labels.push("Shift");
                }
            }
            "win" | "super" | "meta" | "cmd" => {
                if (mods & MOD_WIN.0) == 0 {
                    mods |= MOD_WIN.0;
                    mod_labels.push("Win");
                }
            }
            other => {
                if vk.is_some() {
                    return Err(ShellWin32Error::InvalidState(format!(
                        "multiple primary keys in hotkey spec '{spec}'"
                    )));
                }
                let parsed = parse_vk_token(other).ok_or_else(|| {
                    ShellWin32Error::InvalidState(format!(
                        "unknown key '{token}' in hotkey spec '{spec}'"
                    ))
                })?;
                vk = Some(parsed);
            }
        }
    }

    if mods == 0 {
        return Err(ShellWin32Error::InvalidState(format!(
            "hotkey spec '{spec}' must include at least one modifier (Ctrl/Alt/Shift/Win)"
        )));
    }
    let (vk_code, key_label) = vk.ok_or_else(|| {
        ShellWin32Error::InvalidState(format!("hotkey spec '{spec}' is missing a key"))
    })?;

    let mut parts: Vec<String> = mod_labels.into_iter().map(String::from).collect();
    parts.push(key_label);

    Ok(HotkeySpec {
        modifiers: mods,
        vk: vk_code,
        label: parts.join("+"),
    })
}

fn parse_vk_token(lower: &str) -> Option<(u32, String)> {
    match lower {
        "space" | "spacebar" => Some((0x20, "Space".into())),
        "tab" => Some((0x09, "Tab".into())),
        "enter" | "return" => Some((0x0D, "Enter".into())),
        "esc" | "escape" => Some((0x1B, "Esc".into())),
        "backtick" | "grave" | "`" => Some((0xC0, "`".into())),
        "slash" | "/" => Some((0xBF, "/".into())),
        _ => {
            if lower.len() == 1 {
                let b = lower.as_bytes()[0];
                if b.is_ascii_lowercase() {
                    let upper = b.to_ascii_uppercase();
                    return Some((upper as u32, (upper as char).to_string()));
                }
                if b.is_ascii_digit() {
                    return Some((b as u32, (b as char).to_string()));
                }
            }
            if let Some(rest) = lower.strip_prefix('f')
                && let Ok(n) = rest.parse::<u32>()
                && (1..=24).contains(&n)
            {
                return Some((0x6F + n, format!("F{n}")));
            }
            None
        }
    }
}

/// Multi-hotkey background listener managing BOTH:
/// - `ESCAPE_HOTKEY_ID` (`Ctrl + Alt + Shift + Q`) — always required; immediately executes
///   [`emergency_restore_all()`] and invokes `on_escape`.
/// - `SPOTLIGHT_HOTKEY_ID` (default `Alt + Space`, configurable via `--launcher-hotkey`) —
///   invokes `on_spotlight()` repeatedly without stopping the escape listener.
pub struct GlobalHotkeyListener {
    thread_id: Arc<AtomicU32>,
    escape_triggered: Arc<AtomicBool>,
    escape_registered: bool,
    spotlight_registered: bool,
    join_handle: Option<JoinHandle<()>>,
}

impl GlobalHotkeyListener {
    /// Starts the background Win32 message-loop thread listening for `Ctrl + Alt + Shift + Q`
    /// emergency escape and optional `spotlight_spec`.
    ///
    /// Resilient against `ERROR_HOTKEY_ALREADY_REGISTERED`: if either hotkey is already held by
    /// another process, logs a warning to `stderr` while still registering the other hotkey and
    /// keeping the `WM_HOTKEY` loop active for both `ESCAPE_HOTKEY_ID` and `SPOTLIGHT_HOTKEY_ID`.
    pub fn start<FE, FS>(
        spotlight_spec: Option<HotkeySpec>,
        on_escape: FE,
        on_spotlight: FS,
    ) -> Result<Self>
    where
        FE: FnOnce() + Send + 'static,
        FS: Fn() + Send + 'static,
    {
        let (tx, rx) = mpsc::sync_channel::<Result<(u32, bool, bool)>>(1);
        let thread_id = Arc::new(AtomicU32::new(0));
        let escape_triggered = Arc::new(AtomicBool::new(false));

        let tid_clone = Arc::clone(&thread_id);
        let trig_clone = Arc::clone(&escape_triggered);

        let join_handle = thread::Builder::new()
            .name("shell-win32-global-hotkeys".into())
            .spawn(move || {
                struct TidClearGuard(Arc<AtomicU32>);
                impl Drop for TidClearGuard {
                    fn drop(&mut self) {
                        self.0.store(0, Ordering::Release);
                    }
                }
                let mut msg = MSG::default();
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                }
                let tid = unsafe { GetCurrentThreadId() };
                tid_clone.store(tid, Ordering::Release);
                let _tid_guard = TidClearGuard(tid_clone);

                let escape_registered = match register_escape_hotkey(0, ESCAPE_HOTKEY_ID) {
                    Ok(()) => true,
                    Err(err) => {
                        eprintln!(
                            "[shell-win32] warning: RegisterHotKey(Ctrl+Alt+Shift+Q) failed ({err}); keeping WM_HOTKEY pump active for Spotlight & direct WM_HOTKEY delivery"
                        );
                        false
                    }
                };

                let spotlight_registered = if let Some(ref spec) = spotlight_spec {
                    match unsafe {
                        RegisterHotKey(None, SPOTLIGHT_HOTKEY_ID, spec.win32_modifiers(), spec.vk)
                    } {
                        Ok(()) => true,
                        Err(err) => {
                            eprintln!(
                                "[shell-win32] warning: RegisterHotKey({}) failed ({err}); Spotlight hotkey disabled while WM_HOTKEY pump remains active",
                                spec.label
                            );
                            false
                        }
                    }
                } else {
                    false
                };

                let _ = tx.send(Ok((tid, escape_registered, spotlight_registered)));

                let mut escape_cb = Some(on_escape);
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                        if msg.message == WM_HOTKEY {
                            if msg.wParam == WPARAM(ESCAPE_HOTKEY_ID as usize) {
                                emergency_restore_all();
                                trig_clone.store(true, Ordering::Release);
                                if let Some(cb) = escape_cb.take() {
                                    cb();
                                }
                                break;
                            } else if msg.wParam == WPARAM(SPOTLIGHT_HOTKEY_ID as usize) {
                                on_spotlight();
                                continue;
                            }
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }

                if spotlight_registered {
                    unregister_escape_hotkey(0, SPOTLIGHT_HOTKEY_ID);
                }
                if escape_registered {
                    unregister_escape_hotkey(0, ESCAPE_HOTKEY_ID);
                }
            })
            .map_err(|e| {
                ShellWin32Error::InvalidState(format!("spawn global hotkey thread: {e}"))
            })?;

        match rx.recv() {
            Ok(Ok((_tid, escape_registered, spotlight_registered))) => Ok(Self {
                thread_id,
                escape_triggered,
                escape_registered,
                spotlight_registered,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(ShellWin32Error::InvalidState(
                    "global hotkey thread terminated before startup".into(),
                ))
            }
        }
    }

    /// Returns `true` if `Ctrl + Alt + Shift + Q` has been triggered.
    pub fn is_escape_triggered(&self) -> bool {
        self.escape_triggered.load(Ordering::Acquire)
    }

    /// Returns `true` if `Ctrl + Alt + Shift + Q` was successfully registered with Windows.
    pub fn is_escape_registered(&self) -> bool {
        self.escape_registered
    }

    /// Returns `true` if the Spotlight hotkey was successfully registered with Windows.
    pub fn is_spotlight_registered(&self) -> bool {
        self.spotlight_registered
    }
}

impl Drop for GlobalHotkeyListener {
    fn drop(&mut self) {
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

const INSTANCE_REPLACE_EVENT_NAME: PCWSTR = w!("Local\\RuneMacShellReplaceEvent");

/// Returns `true` while a live `shell-app` instance currently owns `Local\RuneMacShellReplaceEvent`.
pub fn is_previous_shell_instance_active() -> bool {
    unsafe {
        OpenEventW(EVENT_MODIFY_STATE, false, INSTANCE_REPLACE_EVENT_NAME)
            .ok()
            .and_then(OwnedHandle::from_raw)
            .is_some()
    }
}

/// Signals any previously running live `shell-app` instance to restore native Windows shell
/// state cleanly (`emergency_restore_all()`) and exit. Returns `true` if an active instance
/// event was found and signaled.
pub fn signal_previous_shell_instance() -> bool {
    unsafe {
        if let Ok(raw) = OpenEventW(EVENT_MODIFY_STATE, false, INSTANCE_REPLACE_EVENT_NAME)
            && let Some(handle) = OwnedHandle::from_raw(raw)
        {
            let _ = SetEvent(handle.0);
            return true;
        }
    }
    false
}

const INSTANCE_STARTUP_MUTEX_NAME: &str = "Local\\RuneMacShellStartupMutex";

/// Inter-process startup mutex serializing double-click or relaunch instance handoff before
/// GPU/UI initialization and early `InstanceReplaceListener` registration.
pub struct InstanceStartupLock {
    handle: OwnedHandle,
}

impl std::fmt::Debug for InstanceStartupLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstanceStartupLock").finish_non_exhaustive()
    }
}

impl InstanceStartupLock {
    /// Acquires `Local\RuneMacShellStartupMutex`, waiting up to `timeout`.
    pub fn acquire_with_timeout(timeout: std::time::Duration) -> Option<Self> {
        Self::acquire_named_with_timeout(INSTANCE_STARTUP_MUTEX_NAME, timeout)
    }

    /// Acquires the named Win32 mutex, waiting up to `timeout` (recovering `WAIT_ABANDONED`).
    pub fn acquire_named_with_timeout(name: &str, timeout: std::time::Duration) -> Option<Self> {
        let wide_name = HSTRING::from(name);
        let raw = unsafe { CreateMutexW(None, false, &wide_name) }.ok()?;
        let handle = OwnedHandle::from_raw(raw)?;
        let timeout_ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        let wait = unsafe { WaitForSingleObject(handle.0, timeout_ms) };
        if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
            Some(Self { handle })
        } else {
            None
        }
    }
}

impl Drop for InstanceStartupLock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.handle.0);
        }
    }
}

/// Listens for `Local\RuneMacShellReplaceEvent` on a background thread so a newly launched
/// `shell-app` cleanly hands over control and the older instance restores & exits without
/// `taskkill /F`.
pub struct InstanceReplaceListener {
    stop_event: isize,
    join_handle: Option<JoinHandle<()>>,
}

impl InstanceReplaceListener {
    /// Starts the named-event replace listener and invokes `on_replace` if another live
    /// instance requests handoff.
    pub fn start<F>(on_replace: F) -> Result<Self>
    where
        F: FnOnce() + Send + 'static,
    {
        let replace_raw_handle = unsafe {
            CreateEventW(None, false, false, INSTANCE_REPLACE_EVENT_NAME).map_err(|e| {
                ShellWin32Error::win32("CreateEventW(RuneMacShellReplaceEvent)", e)
            })?
        };
        let replace_guard = OwnedHandle::from_raw(replace_raw_handle).ok_or_else(|| {
            ShellWin32Error::InvalidState("CreateEventW(RuneMacShellReplaceEvent) null".into())
        })?;
        let _ = unsafe { ResetEvent(replace_guard.0) };

        let stop_raw_handle = unsafe {
            CreateEventW(None, true, false, None)
                .map_err(|e| ShellWin32Error::win32("CreateEventW(InstanceReplaceStop)", e))?
        };
        let stop_guard = OwnedHandle::from_raw(stop_raw_handle).ok_or_else(|| {
            ShellWin32Error::InvalidState("CreateEventW(InstanceReplaceStop) null".into())
        })?;

        let replace_raw = replace_guard.0.0 as isize;
        let stop_raw = stop_guard.0.0 as isize;

        let join_handle = thread::Builder::new()
            .name("shell-instance-replace".to_string())
            .spawn(move || {
                let replace_h = HANDLE(replace_raw as *mut c_void);
                let _replace_owned = OwnedHandle::from_raw(replace_h);
                let stop_h = HANDLE(stop_raw as *mut c_void);
                let handles = [replace_h, stop_h];
                let wait_res = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                if wait_res == WAIT_OBJECT_0 {
                    on_replace();
                    // Keep `Local\RuneMacShellReplaceEvent` alive until `Drop` signals `stop_h`
                    // (or 1,000 ms bound), so a newly launched instance waits for full teardown.
                    unsafe {
                        let _ = WaitForSingleObject(stop_h, 1_000);
                    }
                }
                drop(_replace_owned);
            })
            .map_err(|e| ShellWin32Error::InvalidState(format!("spawn instance replace thread: {e}")))?;

        // Thread now owns `replace_guard`; `Self::drop` owns `stop_guard`.
        let _ = replace_guard.into_raw();
        let _ = stop_guard.into_raw();

        Ok(Self {
            stop_event: stop_raw,
            join_handle: Some(join_handle),
        })
    }
}

impl Drop for InstanceReplaceListener {
    fn drop(&mut self) {
        if self.stop_event != 0 {
            let stop_h = HANDLE(self.stop_event as *mut c_void);
            let _stop_owned = OwnedHandle::from_raw(stop_h);
            unsafe {
                let _ = SetEvent(stop_h);
            }
            if let Some(handle) = self.join_handle.take() {
                let _ = handle.join();
            }
            self.stop_event = 0;
        }
    }
}

