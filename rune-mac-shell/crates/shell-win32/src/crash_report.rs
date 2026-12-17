//! Early crash diagnostics for panic, unhandled Win32 SEH exceptions, and fatal runtime exits.
//!
//! Writes structured reports to `%TEMP%\rune-mac-shell-crash.log` even when the Release binary
//! runs with `windows_subsystem = "windows"` and `--debug-log` was not passed.

use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::core::PCWSTR;

const CRASH_LOG_FILE_NAME: &str = "rune-mac-shell-crash.log";

static SEH_FILTER_INSTALLED: Once = Once::new();
static CRASH_HANDLER_ENTERED: AtomicBool = AtomicBool::new(false);

/// Returns `%TEMP%\rune-mac-shell-crash.log`.
pub fn crash_log_path() -> PathBuf {
    std::env::temp_dir().join(CRASH_LOG_FILE_NAME)
}

/// Appends a formatted crash entry to [`crash_log_path`] and echoes it to the session logger.
pub fn write_crash_report(kind: &str, detail: &str) {
    let path = crash_log_path();
    let _ = write_crash_report_to(&path, kind, detail);
    crate::logger::log_error(format!("[crash:{kind}] {detail}"));
    crate::logger::flush_shell_logger();
}

/// Appends a formatted crash entry to `path`.
pub fn write_crash_report_to(path: &Path, kind: &str, detail: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = fs::create_dir_all(parent);
    }
    let ts_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let pid = std::process::id();
    let tid = unsafe { GetCurrentThreadId() };
    let thread_name = std::thread::current()
        .name()
        .unwrap_or("<unnamed>")
        .to_string();
    let exe_path = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "<unknown>".to_string());
    let log_path = crate::logger::log_file_path().display().to_string();
    let version = env!("CARGO_PKG_VERSION");

    let mut recent_section = String::new();
    let recent_events = crate::logger::recent_flight_recorder_lines_nonblocking(32);
    if !recent_events.is_empty() {
        recent_section.push_str("recent_flight_recorder:\n");
        for line in &recent_events {
            recent_section.push_str("  ");
            recent_section.push_str(line);
            recent_section.push('\n');
        }
    }

    let entry = format!(
        "=== rune-mac-shell crash report ===\n\
         unix_secs: {ts_secs}\n\
         version: {version}\n\
         pid: {pid}\n\
         tid: {tid}\n\
         thread: {thread_name}\n\
         kind: {kind}\n\
         exe: {exe_path}\n\
         session_log: {log_path}\n\
         detail: {detail}\n\
         {recent_section}\n"
    );

    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(entry.as_bytes())?;
    let _ = file.flush();
    Ok(())
}

/// Formats and records a Rust panic into [`crash_log_path`] (and session log).
pub fn record_panic_to_crash_log(panic_info: &PanicHookInfo<'_>) {
    let payload = if let Some(s) = panic_info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = panic_info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    };
    let location = panic_info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
        .unwrap_or_else(|| "<unknown location>".to_string());
    write_crash_report("panic", &format!("at {location}: {payload}"));
}

/// Installs the process-wide Win32 `SetUnhandledExceptionFilter` hook once.
///
/// Captures unhandled native exceptions (including stack overflow or access violations in native
/// COM/DirectComposition/Winit calls), writes [`crash_log_path`], restores Windows desktop/taskbar
/// state via [`crate::explorer_guard::emergency_restore_all`], and continues normal OS fault
/// reporting (`EXCEPTION_CONTINUE_SEARCH = 0`).
pub fn install_unhandled_exception_filter() {
    SEH_FILTER_INSTALLED.call_once(|| unsafe {
        let _ = SetUnhandledExceptionFilter(Some(unhandled_exception_filter));
    });
}

fn describe_fault_module(addr: usize) -> String {
    if addr == 0 {
        return "<null>".to_string();
    }
    let mut hmod = HMODULE::default();
    let flags =
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    let ok = unsafe {
        GetModuleHandleExW(flags, PCWSTR(addr as *const u16), &mut hmod)
    };
    if ok.is_err() || hmod.is_invalid() {
        return "<unknown-module>".to_string();
    }
    let base = hmod.0 as usize;
    let offset = addr.saturating_sub(base);
    let mut buf = [0u16; 520];
    let len = unsafe { GetModuleFileNameW(Some(hmod), &mut buf) } as usize;
    let name = if len > 0 && len <= buf.len() {
        String::from_utf16_lossy(&buf[..len])
    } else {
        "<module>".to_string()
    };
    format!("{name}+0x{offset:x}")
}

unsafe extern "system" fn unhandled_exception_filter(
    exception_info: *const EXCEPTION_POINTERS,
) -> i32 {
    if CRASH_HANDLER_ENTERED.swap(true, Ordering::AcqRel) {
        return 0;
    }

    let detail = unsafe {
        if exception_info.is_null() {
            "EXCEPTION_POINTERS was null".to_string()
        } else {
            let record = (*exception_info).ExceptionRecord;
            if record.is_null() {
                "ExceptionRecord was null".to_string()
            } else {
                let code = (*record).ExceptionCode.0 as u32;
                let flags = (*record).ExceptionFlags;
                let addr = (*record).ExceptionAddress as *const c_void as usize;
                let module = describe_fault_module(addr);
                format!(
                    "code=0x{code:08X} flags=0x{flags:08X} addr=0x{addr:016X} module={module}"
                )
            }
        }
    };

    // Write directly to `%TEMP%\rune-mac-shell-crash.log` without taking the session logger lock,
    // which might already be held by the faulting thread.
    let _ = write_crash_report_to(&crash_log_path(), "unhandled_exception", &detail);
    crate::explorer_guard::emergency_restore_all();

    0 // EXCEPTION_CONTINUE_SEARCH
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_crash_report_to_appends_structured_entry() {
        let dir = std::env::temp_dir().join(format!(
            "shell_win32_crash_report_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("nested").join("crash.log");
        write_crash_report_to(&path, "panic", "boom at widget:42").expect("write crash report");
        write_crash_report_to(&path, "runtime_error", "exit failure").expect("append crash report");

        let body = fs::read_to_string(&path).expect("read crash report");
        assert!(body.contains("kind: panic"));
        assert!(body.contains("detail: boom at widget:42"));
        assert!(body.contains("kind: runtime_error"));
        assert!(body.contains("detail: exit failure"));
        assert!(body.contains(&format!("pid: {}", std::process::id())));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn describe_fault_module_handles_current_function_address() {
        let addr = describe_fault_module as *const () as usize;
        let resolved = describe_fault_module(addr);
        assert!(resolved.contains("+0x"), "unexpected module description: {resolved}");
        assert_eq!(describe_fault_module(0), "<null>");
    }
}
