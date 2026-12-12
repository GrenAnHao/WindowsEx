use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rune_script::runtime::VmResult;
use rune_script::{ContextError, Module};
use shell_widget_ir::{WidgetDiagnosticLevel, WidgetLogEntry};

use crate::host::context::{HostExecSlot, current_exec_ctx};

const MAX_LOG_ENTRIES: usize = 200;

/// Thread-safe 200-entry Dev Mode circular log buffer with zero allocation when inactive.
#[derive(Clone)]
pub struct HostLogBuffer {
    enabled: Arc<AtomicBool>,
    entries: Arc<Mutex<VecDeque<WidgetLogEntry>>>,
}

impl Default for HostLogBuffer {
    fn default() -> Self {
        Self::new(false)
    }
}

impl HostLogBuffer {
    /// Creates a new log ring buffer (`enabled = false` drops writes immediately in prod).
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(enabled)),
            entries: Arc::new(Mutex::new(VecDeque::with_capacity(64))),
        }
    }

    /// Enables or disables log collection dynamically when switching Dev Mode.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
    }

    /// Returns `true` when Dev Mode log capture is active.
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    /// Pushes a structured diagnostic entry if enabled.
    pub fn push(
        &self,
        level: WidgetDiagnosticLevel,
        source: impl Into<String>,
        message: impl Into<String>,
    ) {
        if !self.enabled.load(Ordering::Acquire) {
            return;
        }
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        if let Ok(mut buf) = self.entries.lock() {
            if buf.len() >= MAX_LOG_ENTRIES {
                buf.pop_front();
            }
            buf.push_back(WidgetLogEntry {
                timestamp_ms,
                level,
                source: source.into(),
                message: message.into(),
            });
        }
    }

    pub fn push_info(&self, source: impl Into<String>, message: impl Into<String>) {
        self.push(WidgetDiagnosticLevel::Info, source, message);
    }

    pub fn push_warn(&self, source: impl Into<String>, message: impl Into<String>) {
        self.push(WidgetDiagnosticLevel::Warn, source, message);
    }

    pub fn push_error(&self, source: impl Into<String>, message: impl Into<String>) {
        self.push(WidgetDiagnosticLevel::Error, source, message);
    }

    /// Ingests raw UTF-8 text drained from `rune::modules::capture_io::CaptureIo`.
    pub fn push_capture_io_text(&self, text: &str) {
        for line in text.lines() {
            let trimmed = line.trim_end();
            if !trimmed.is_empty() {
                self.push(WidgetDiagnosticLevel::Debug, "stdout", trimmed);
            }
        }
    }

    /// Clones current log entries oldest-first for `WidgetDevInspector`.
    pub fn snapshot(&self) -> Vec<WidgetLogEntry> {
        self.entries
            .lock()
            .map(|buf| buf.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Clears captured logs in Dev Mode.
    pub fn clear(&self) {
        if let Ok(mut buf) = self.entries.lock() {
            buf.clear();
        }
    }
}

/// Registers always-available `::host::log::{debug,info,warn,error}` routed dynamically to
/// the active per-instance [`HostExecContext`] (with compile-time fallback) and silent
/// `::std::io` stubs when `dev_mode == false`.
pub fn install_log_and_noop_io_modules(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
    fallback_log_buf: Option<HostLogBuffer>,
    dev_mode: bool,
) -> Result<(), ContextError> {
    let mut log_mod = Module::with_crate_item("host", ["log"])?;
    install_log_level(
        &mut log_mod,
        "debug",
        WidgetDiagnosticLevel::Debug,
        exec_slot.clone(),
        fallback_log_buf.clone(),
    )?;
    install_log_level(
        &mut log_mod,
        "info",
        WidgetDiagnosticLevel::Info,
        exec_slot.clone(),
        fallback_log_buf.clone(),
    )?;
    install_log_level(
        &mut log_mod,
        "warn",
        WidgetDiagnosticLevel::Warn,
        exec_slot.clone(),
        fallback_log_buf.clone(),
    )?;
    install_log_level(
        &mut log_mod,
        "error",
        WidgetDiagnosticLevel::Error,
        exec_slot,
        fallback_log_buf,
    )?;
    ctx.install(log_mod)?;

    if !dev_mode {
        let mut io_noop = Module::with_crate_item("std", ["io"])?;
        io_noop.function("print", |_: &str| VmResult::Ok(())).build()?;
        io_noop.function("println", |_: &str| VmResult::Ok(())).build()?;
        io_noop
            .raw_function("dbg", |_stack, _addr, _args, _out| VmResult::Ok(()))
            .build()?;
        ctx.install(io_noop)?;
    }
    Ok(())
}

fn install_log_level(
    module: &mut Module,
    name: &'static str,
    level: WidgetDiagnosticLevel,
    exec_slot: HostExecSlot,
    fallback_log_buf: Option<HostLogBuffer>,
) -> Result<(), ContextError> {
    module
        .function(name, move |msg: &str| {
            if let Some(host) = current_exec_ctx(&exec_slot) {
                host.logs.push(level, "script", msg);
            } else if let Some(buf) = &fallback_log_buf {
                buf.push(level, "script", msg);
            }
        })
        .build()?;
    Ok(())
}
