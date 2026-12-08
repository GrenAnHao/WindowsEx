//! Write-Ahead Log (WAL) named shared-memory watchdog (`Local\StageMgrWatchdog_<MAIN_PID>`)
//! and `--stage-watchdog <MAIN_PID>` out-of-process self-spawned crash escape hatch.
//!
//! Guarantees that even on `SIGKILL` / `TerminateProcess` / panic / Ctrl+C, every Stage-Manager
//! cloaked external window has its `WS_EX_LAYERED`, `LWA_ALPHA`, `DWMWA_CLOAK`, and minimized
//! state restored idempotently without ever touching `explorer.exe`.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicI32, AtomicIsize, AtomicU32, AtomicUsize, Ordering};

use shell_win32::{OwnedHandle, register_extra_emergency_restore_hook};
use windows::Win32::Foundation::{
    COLORREF, HANDLE, HWND, INVALID_HANDLE_VALUE, STILL_ACTIVE,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAK, DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
};
use windows::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, CreateProcessW, GetCurrentProcessId,
    INFINITE, PROCESS_INFORMATION, PROCESS_SYNCHRONIZE, STARTUPINFOW, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, IsWindow, LWA_ALPHA, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetLayeredWindowAttributes,
    SetWindowLongPtrW, SetWindowPos, ShowWindowAsync, WS_EX_LAYERED,
};
use windows::core::{HSTRING, PWSTR};

/// Shared section magic tag (`"STGW"`).
pub const STAGE_WATCHDOG_MAGIC: u32 = 0x5354_4757;
/// Shared section schema version.
pub const STAGE_WATCHDOG_VERSION: u32 = 1;
/// Maximum concurrent cloaked HWNDs tracked in the lock-free WAL table (`128`).
pub const STAGE_WATCHDOG_CAPACITY: usize = 128;

pub const WAL_STATE_EMPTY: u32 = 0;
pub const WAL_STATE_ARMED: u32 = 1;
pub const WAL_STATE_RESTORING: u32 = 2;

pub const CLOAK_FLAG_ADDED_LAYERED: u32 = 1 << 0;
pub const CLOAK_FLAG_HAD_LAYERED: u32 = 1 << 1;
pub const CLOAK_FLAG_DWM_CLOAK: u32 = 1 << 2;
pub const CLOAK_FLAG_MINIMIZED: u32 = 1 << 3;
pub const CLOAK_FLAG_TRANSITIONS_DISABLED: u32 = 1 << 4;

static ACTIVE_SHM_TABLE_PTR: AtomicUsize = AtomicUsize::new(0);

/// Single WAL slot representing one Stage-Manager-cloaked external window.
#[repr(C)]
pub struct WatchdogShmSlot {
    pub hwnd: AtomicIsize,
    pub orig_ex_style: AtomicI32,
    pub flags: AtomicU32,
    /// Low byte: original alpha; bits `8..16`: original LWA flags when `CLOAK_FLAG_HAD_LAYERED` set.
    pub orig_lwa_packed: AtomicU32,
    pub state: AtomicU32,
}

impl WatchdogShmSlot {
    fn clear_empty(&self) {
        self.hwnd.store(0, Ordering::Relaxed);
        self.orig_ex_style.store(0, Ordering::Relaxed);
        self.flags.store(0, Ordering::Relaxed);
        self.orig_lwa_packed.store(0, Ordering::Relaxed);
        self.state.store(WAL_STATE_EMPTY, Ordering::Release);
    }
}

/// Lock-free `#[repr(C)]` WAL table mapped into `Local\StageMgrWatchdog_<MAIN_PID>`.
#[repr(C)]
pub struct WatchdogShmTable {
    pub magic: u32,
    pub version: u32,
    pub main_pid: u32,
    pub count: AtomicU32,
    pub slots: [WatchdogShmSlot; STAGE_WATCHDOG_CAPACITY],
}

impl WatchdogShmTable {
    /// Initializes header metadata and clears all slots cleanly in place (useful for heap/test
    /// buffers as well as freshly mapped shared sections).
    pub fn init_in_place(&mut self, main_pid: u32) {
        self.magic = STAGE_WATCHDOG_MAGIC;
        self.version = STAGE_WATCHDOG_VERSION;
        self.main_pid = main_pid;
        self.count.store(0, Ordering::Release);
        for slot in &self.slots {
            slot.clear_empty();
        }
    }

    /// WAL Step 1: Claims an empty slot (`0 -> 2`), writes `orig_ex_style`/`flags`/`hwnd`, and
    /// publishes `state = 1` (`Release`) strictly BEFORE mutating the target window.
    pub fn wal_arm_slot(
        &self,
        hwnd: isize,
        orig_ex_style: i32,
        flags: u32,
        orig_lwa_packed: u32,
    ) -> bool {
        if hwnd == 0 {
            return false;
        }
        // Reuse existing armed slot if re-arming the same HWND.
        for slot in &self.slots {
            if slot.state.load(Ordering::Acquire) == WAL_STATE_ARMED
                && slot.hwnd.load(Ordering::Acquire) == hwnd
                && slot
                    .state
                    .compare_exchange(
                        WAL_STATE_ARMED,
                        WAL_STATE_RESTORING,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok()
            {
                slot.orig_ex_style.store(orig_ex_style, Ordering::Relaxed);
                slot.flags.store(flags, Ordering::Relaxed);
                slot.orig_lwa_packed.store(orig_lwa_packed, Ordering::Relaxed);
                slot.state.store(WAL_STATE_ARMED, Ordering::Release);
                return true;
            }
        }
        // Otherwise claim the first empty slot (`0 -> 2`), write payload, then publish `1`.
        for slot in &self.slots {
            if slot
                .state
                .compare_exchange(
                    WAL_STATE_EMPTY,
                    WAL_STATE_RESTORING,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                slot.hwnd.store(hwnd, Ordering::Relaxed);
                slot.orig_ex_style.store(orig_ex_style, Ordering::Relaxed);
                slot.flags.store(flags, Ordering::Relaxed);
                slot.orig_lwa_packed.store(orig_lwa_packed, Ordering::Relaxed);
                slot.state.store(WAL_STATE_ARMED, Ordering::Release);
                self.recompute_count();
                return true;
            }
        }
        false
    }

    /// WAL Step 2: Releases an armed slot (`1 -> 0`) strictly AFTER the target window was
    /// uncloaked and restored.
    pub fn wal_release_slot(&self, hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        let mut released = false;
        for slot in &self.slots {
            if slot.state.load(Ordering::Acquire) == WAL_STATE_ARMED
                && slot.hwnd.load(Ordering::Acquire) == hwnd
                && slot
                    .state
                    .compare_exchange(
                        WAL_STATE_ARMED,
                        WAL_STATE_RESTORING,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok()
            {
                slot.clear_empty();
                released = true;
            }
        }
        if released {
            self.recompute_count();
        }
        released
    }

    /// Releases the WAL watchdog slot after reveal/purge completes (alias for [`Self::wal_release_slot`]).
    #[inline]
    pub fn unregister_after_reveal(&self, hwnd: isize) -> bool {
        self.wal_release_slot(hwnd)
    }

    /// Claims every armed slot (`1 -> 2` `AcqRel`), invokes `restore_fn(hwnd, orig_ex_style, flags,
    /// orig_lwa_packed)`, and resets each slot to `0`. Safe to run concurrently from watchdog/hook.
    pub fn drain_and_restore_with<F>(&self, mut restore_fn: F) -> usize
    where
        F: FnMut(isize, i32, u32, u32),
    {
        if self.magic != STAGE_WATCHDOG_MAGIC || self.version != STAGE_WATCHDOG_VERSION {
            return 0;
        }
        let mut restored = 0usize;
        for slot in &self.slots {
            if slot
                .state
                .compare_exchange(
                    WAL_STATE_ARMED,
                    WAL_STATE_RESTORING,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                let hwnd = slot.hwnd.load(Ordering::Acquire);
                let orig_ex = slot.orig_ex_style.load(Ordering::Acquire);
                let flags = slot.flags.load(Ordering::Acquire);
                let lwa_packed = slot.orig_lwa_packed.load(Ordering::Acquire);
                slot.clear_empty();
                if hwnd != 0 {
                    restore_fn(hwnd, orig_ex, flags, lwa_packed);
                    restored += 1;
                }
            }
        }
        self.recompute_count();
        restored
    }

    fn recompute_count(&self) {
        let mut n = 0u32;
        for slot in &self.slots {
            if slot.state.load(Ordering::Acquire) == WAL_STATE_ARMED {
                n += 1;
            }
        }
        self.count.store(n, Ordering::Release);
    }
}

struct MappedViewGuard(MEMORY_MAPPED_VIEW_ADDRESS);

impl Drop for MappedViewGuard {
    fn drop(&mut self) {
        if !self.0.Value.is_null() {
            // SAFETY: Valid mapped view created via `MapViewOfFile`.
            unsafe {
                let _ = UnmapViewOfFile(self.0);
            }
            self.0 = MEMORY_MAPPED_VIEW_ADDRESS { Value: std::ptr::null_mut() };
        }
    }
}

/// Parent-side RAII guard owning `Local\StageMgrWatchdog_<MAIN_PID>`, the emergency restore hook,
/// and the spawned `--stage-watchdog` child process handle.
pub struct WatchdogShmGuard {
    _mapping_handle: OwnedHandle,
    _view: MappedViewGuard,
    table_ptr: *mut WatchdogShmTable,
    _child_proc: Option<OwnedHandle>,
}

// SAFETY: `table_ptr` points to page-backed shared memory containing atomic fields, touched
// cleanly on `T4` and dropped cleanly when `Service` exits.
unsafe impl Send for WatchdogShmGuard {}
unsafe impl Sync for WatchdogShmGuard {}

impl WatchdogShmGuard {
    /// Creates `Local\StageMgrWatchdog_<MAIN_PID>`, registers in-process panic/Ctrl+C restore
    /// hook, and spawns the out-of-process `--stage-watchdog <MAIN_PID>` sentinel.
    pub fn create_and_spawn() -> Result<Self, String> {
        let main_pid = unsafe { GetCurrentProcessId() };
        let name = format!("Local\\StageMgrWatchdog_{main_pid}");
        let name_w = HSTRING::from(&name);
        let size = size_of::<WatchdogShmTable>() as u32;

        // SAFETY: Valid section size and name; anonymous paging-file backed section (`INVALID_HANDLE_VALUE`).
        let map_handle = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size,
                &name_w,
            )
        }
        .map_err(|e| format!("CreateFileMappingW({name}): {e}"))?;
        let owned_map = OwnedHandle(map_handle);

        let view = unsafe { MapViewOfFile(owned_map.0, FILE_MAP_ALL_ACCESS, 0, 0, size as usize) };
        if view.Value.is_null() {
            return Err(format!("MapViewOfFile({name}) returned null"));
        }
        let table_ptr = view.Value.cast::<WatchdogShmTable>();
        // SAFETY: Shared memory view is at least `size_of::<WatchdogShmTable>()` bytes and zero-initialized.
        unsafe {
            (*table_ptr).init_in_place(main_pid);
        }
        ACTIVE_SHM_TABLE_PTR.store(table_ptr as usize, Ordering::Release);
        register_extra_emergency_restore_hook(in_process_emergency_restore);

        let child_proc = spawn_watchdog_child(main_pid);
        Ok(Self {
            _mapping_handle: owned_map,
            _view: MappedViewGuard(view),
            table_ptr,
            _child_proc: child_proc,
        })
    }

    #[inline]
    pub fn table(&self) -> &WatchdogShmTable {
        // SAFETY: Valid for the lifetime of `WatchdogShmGuard` (cleared before unmapping in `Drop`).
        unsafe { &*self.table_ptr }
    }
}

impl Drop for WatchdogShmGuard {
    fn drop(&mut self) {
        let _ = emergency_restore_shm_table(self.table());
        ACTIVE_SHM_TABLE_PTR.store(0, Ordering::Release);
    }
}

/// Callback registered with `shell_win32::register_extra_emergency_restore_hook` for panic /
/// Ctrl+C / `WM_ENDSESSION` immediate in-process restoration.
pub fn in_process_emergency_restore() {
    let raw = ACTIVE_SHM_TABLE_PTR.load(Ordering::Acquire);
    if raw != 0 {
        // SAFETY: Pointer remains valid while `ACTIVE_SHM_TABLE_PTR` is non-zero (`WatchdogShmGuard`
        // zeroes it strictly before `UnmapViewOfFile`).
        let table = unsafe { &*(raw as *const WatchdogShmTable) };
        let _ = emergency_restore_shm_table(table);
    }
}

/// Restores every armed window recorded inside `table` via Win32 (`LWA_ALPHA=255`, `GWL_EXSTYLE`,
/// `DWMWA_CLOAK=0`, `DWMWA_TRANSITIONS_FORCEDISABLED=0`, `SW_SHOWNOACTIVATE`).
pub fn emergency_restore_shm_table(table: &WatchdogShmTable) -> usize {
    table.drain_and_restore_with(restore_single_cloaked_hwnd)
}

fn restore_single_cloaked_hwnd(raw_hwnd: isize, orig_ex_style: i32, flags: u32, lwa_packed: u32) {
    let hwnd = HWND(raw_hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    unsafe {
        if (flags & CLOAK_FLAG_DWM_CLOAK) != 0 {
            let zero: u32 = 0;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CLOAK,
                (&zero as *const u32).cast(),
                size_of::<u32>() as u32,
            );
        }
        if (flags & CLOAK_FLAG_MINIMIZED) != 0 {
            let _ = ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE);
        }
        if (flags & CLOAK_FLAG_HAD_LAYERED) != 0 {
            let alpha = (lwa_packed & 0xFF) as u8;
            let restore_alpha = if alpha == 0 { 255 } else { alpha };
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), restore_alpha, LWA_ALPHA);
        } else if (flags & CLOAK_FLAG_ADDED_LAYERED) != 0 {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            let cur_ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let cleaned = if orig_ex_style != 0 {
                orig_ex_style as isize
            } else {
                cur_ex & !(WS_EX_LAYERED.0 as isize)
            };
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, cleaned);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        if (flags & CLOAK_FLAG_TRANSITIONS_DISABLED) != 0 {
            let zero: u32 = 0;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&zero as *const u32).cast(),
                size_of::<u32>() as u32,
            );
        }
    }
}

/// Parses `--stage-watchdog <MAIN_PID>` from `std::env::args()` for early entrypoint dispatch.
pub fn parse_watchdog_arg_from_env() -> Option<u32> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--stage-watchdog"
            && let Some(pid_str) = args.next()
            && let Ok(pid) = pid_str.parse::<u32>()
            && pid != 0
        {
            return Some(pid);
        }
    }
    None
}

/// Sentinel entrypoint executed by the `--stage-watchdog <MAIN_PID>` child process:
/// opens the shared WAL section BEFORE blocking on `WaitForSingleObject(main_pid)` so the section
/// handle remains alive in kernel namespace even if the main process is `SIGKILL`-ed instantaneously!
pub fn run_watchdog_child(main_pid: u32) {
    let name = format!("Local\\StageMgrWatchdog_{main_pid}");
    let name_w = HSTRING::from(&name);

    // Hold our own reference to the section + view BEFORE waiting on parent exit.
    let map_opt = unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, &name_w) }
        .ok()
        .map(OwnedHandle);
    let view_opt = map_opt.as_ref().and_then(|mh| {
        let v = unsafe { MapViewOfFile(mh.0, FILE_MAP_ALL_ACCESS, 0, 0, 0) };
        if v.Value.is_null() { None } else { Some(MappedViewGuard(v)) }
    });

    if let Ok(proc_h) = OwnedHandle::open_process(PROCESS_SYNCHRONIZE, false, main_pid) {
        unsafe {
            let _ = WaitForSingleObject(proc_h.0, INFINITE);
        }
    }

    if let Some(ref view_guard) = view_opt {
        let table = unsafe { &*view_guard.0.Value.cast::<WatchdogShmTable>() };
        let _ = emergency_restore_shm_table(table);
    } else if let Ok(mh) = unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, &name_w) } {
        let owned = OwnedHandle(mh);
        let v = unsafe { MapViewOfFile(owned.0, FILE_MAP_ALL_ACCESS, 0, 0, 0) };
        if !v.Value.is_null() {
            let vg = MappedViewGuard(v);
            let table = unsafe { &*vg.0.Value.cast::<WatchdogShmTable>() };
            let _ = emergency_restore_shm_table(table);
        }
    }
}

fn spawn_watchdog_child(main_pid: u32) -> Option<OwnedHandle> {
    let exe = std::env::current_exe().ok()?;
    let cmd_str = format!("\"{}\" --stage-watchdog {main_pid}", exe.display());
    let mut cmd_w: Vec<u16> = cmd_str.encode_utf16().chain(std::iter::once(0)).collect();

    for flags in [CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW] {
        let si = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..unsafe { zeroed() }
        };
        let mut pi = PROCESS_INFORMATION::default();
        let res = unsafe {
            CreateProcessW(
                None,
                Some(PWSTR(cmd_w.as_mut_ptr())),
                None,
                None,
                false,
                flags,
                None,
                None,
                &si,
                &mut pi,
            )
        };
        if res.is_ok() {
            if !pi.hThread.is_invalid() && !pi.hThread.0.is_null() {
                drop(OwnedHandle(pi.hThread));
            }
            if !pi.hProcess.is_invalid() && !pi.hProcess.0.is_null() {
                return Some(OwnedHandle(pi.hProcess));
            }
            return None;
        }
    }
    let _ = STILL_ACTIVE;
    let _ = HANDLE::default();
    None
}
