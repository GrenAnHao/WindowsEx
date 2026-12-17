use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rune_script::runtime::VmResult;
use rune_script::{ContextError, Module};
use shell_widget_ir::{WidgetDiagnosticLevel, WidgetLogEntry};

use crate::host::context::{fallback_log_clone, with_exec_ctx};

const MAX_LOG_ENTRIES: usize = 200;

/// Thread-safe 200-entry Dev Mode circular log buffer with zero allocation when inactive.
#[derive(Clone)]
pub struct HostLogBuffer {
    enabled: Arc<AtomicBool>,
    entries: Arc<Mutex<VecDeque<WidgetLogEntry>>>,
}

impl Default for HostLogBuffer {
    fn default() -> Self { Self::new(false) }
}

impl HostLogBuffer {
    pub fn new(enabled: bool) -> Self {
        Self { enabled: Arc::new(AtomicBool::new(enabled)), entries: Arc::new(Mutex::new(VecDeque::with_capacity(64))) }
    }
    pub fn set_enabled(&self, enabled: bool) { self.enabled.store(enabled, Ordering::Release); }
    pub fn is_enabled(&self) -> bool { self.enabled.load(Ordering::Acquire) }

    pub fn push(&self, level: WidgetDiagnosticLevel, source: impl Into<String>, message: impl Into<String>) {
        if !self.enabled.load(Ordering::Acquire) { return; }
        let timestamp_ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        if let Ok(mut buf) = self.entries.lock() {
            if buf.len() >= MAX_LOG_ENTRIES { buf.pop_front(); }
            buf.push_back(WidgetLogEntry { timestamp_ms, level, source: source.into(), message: message.into() });
        }
    }

    pub fn push_info(&self, s: impl Into<String>, m: impl Into<String>) { self.push(WidgetDiagnosticLevel::Info, s, m); }
    pub fn push_warn(&self, s: impl Into<String>, m: impl Into<String>) { self.push(WidgetDiagnosticLevel::Warn, s, m); }
    pub fn push_error(&self, s: impl Into<String>, m: impl Into<String>) { self.push(WidgetDiagnosticLevel::Error, s, m); }

    pub fn push_capture_io_text(&self, text: &str) {
        for line in text.lines() {
            let trimmed = line.trim_end();
            if !trimmed.is_empty() { self.push(WidgetDiagnosticLevel::Debug, "stdout", trimmed); }
        }
    }

    pub fn snapshot(&self) -> Vec<WidgetLogEntry> {
        self.entries.lock().map(|b| b.iter().cloned().collect()).unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut buf) = self.entries.lock() { buf.clear(); }
    }
}

/// Registers `::host::log::{debug,info,warn,error}` routed via TLS execution context, and
/// silent `::std::io` stubs when `dev_mode == false`.
pub fn install_log_and_noop_io_modules(ctx: &mut rune_script::Context, dev_mode: bool) -> Result<(), ContextError> {
    let mut log_mod = Module::with_crate_item("host", ["log"])?;
    for (name, level) in [
        ("debug", WidgetDiagnosticLevel::Debug), ("info", WidgetDiagnosticLevel::Info),
        ("warn", WidgetDiagnosticLevel::Warn), ("error", WidgetDiagnosticLevel::Error),
    ] {
        log_mod.function(name, move |msg: &str| {
            if with_exec_ctx(|h| h.logs.push(level, "script", msg)).is_none()
                && let Some(fb) = fallback_log_clone()
            {
                fb.push(level, "script", msg);
            }
        }).build()?;
    }
    ctx.install(log_mod)?;
    if !dev_mode {
        let mut io_noop = Module::with_crate_item("std", ["io"])?;
        io_noop.function("print", |_: &str| VmResult::Ok(())).build()?;
        io_noop.function("println", |_: &str| VmResult::Ok(())).build()?;
        io_noop.raw_function("dbg", |_, _, _, _| VmResult::Ok(())).build()?;
        ctx.install(io_noop)?;
    }
    Ok(())
}
