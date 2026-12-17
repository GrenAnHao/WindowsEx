//! Asynchronous structured shell diagnostic logger & in-memory flight recorder.
//!
//! Writes formatted entries to `%TEMP%\rune-mac-shell.log` on a dedicated low-overhead background
//! writer thread (`0%` idle CPU, `0 B/s` idle disk I/O), keeps a 512-line lock-protected ring
//! buffer in RAM for instant crash/diagnostic dumps, preserves the prior session as
//! `%TEMP%\rune-mac-shell.prev.log`, and rotates logs at 4 MiB (`<= 12 MiB` bounded disk usage).

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::GetCurrentThreadId;

const FLIGHT_RECORDER_CAPACITY: usize = 512;
const ASYNC_CHANNEL_CAPACITY: usize = 1024;
const MAX_LOG_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SIZE_BACKUPS: usize = 2;
const FLUSH_TIMEOUT_MS: u64 = 500;

static LOGGER_INITIALIZED: AtomicBool = AtomicBool::new(false);
static DEBUG_LOG_ENABLED: AtomicBool = AtomicBool::new(false);
static DROPPED_LOG_COUNT: AtomicU64 = AtomicU64::new(0);
static FLIGHT_RECORDER: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
static ASYNC_SENDER: OnceLock<SyncSender<LogMsg>> = OnceLock::new();

struct FlushSignal {
    done: Mutex<bool>,
    cv: Condvar,
}

impl FlushSignal {
    fn new() -> Self {
        Self {
            done: Mutex::new(false),
            cv: Condvar::new(),
        }
    }

    fn notify(&self) {
        if let Ok(mut done) = self.done.lock() {
            *done = true;
            self.cv.notify_all();
        }
    }

    fn wait_timeout(&self, timeout: Duration) {
        let Ok(mut done) = self.done.lock() else {
            return;
        };
        let deadline = Instant::now() + timeout;
        while !*done {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            match self.cv.wait_timeout(done, rem) {
                Ok((next, _)) => done = next,
                Err(_) => break,
            }
        }
    }
}

enum LogMsg {
    Line(String),
    RotateSession { log_path: PathBuf, prev_path: PathBuf },
    Flush(Arc<FlushSignal>),
}

/// Returns the canonical diagnostic log path (`%TEMP%\rune-mac-shell.log`).
pub fn log_file_path() -> PathBuf {
    std::env::temp_dir().join("rune-mac-shell.log")
}

/// Returns the prior-session log archive path (`%TEMP%\rune-mac-shell.prev.log`).
pub fn previous_log_file_path() -> PathBuf {
    std::env::temp_dir().join("rune-mac-shell.prev.log")
}

/// Returns the exported diagnostic bundle path (`%TEMP%\rune-mac-shell-diag.txt`).
pub fn diagnostic_bundle_path() -> PathBuf {
    std::env::temp_dir().join("rune-mac-shell-diag.txt")
}

/// Initializes `%TEMP%\rune-mac-shell.log` (`truncate = true` rotates previous run to `.prev.log`).
pub fn init_shell_logger(truncate: bool) {
    init_shell_logger_with_level(truncate, cfg!(debug_assertions));
}

/// Initializes the asynchronous shell logger with explicit control over verbose `INFO` logging.
pub fn init_shell_logger_with_level(truncate: bool, debug_enabled: bool) {
    DEBUG_LOG_ENABLED.store(debug_enabled, Ordering::Release);
    LOGGER_INITIALIZED.store(true, Ordering::Release);
    let sender = worker_sender();
    if truncate {
        let _ = sender.try_send(LogMsg::RotateSession {
            log_path: log_file_path(),
            prev_path: previous_log_file_path(),
        });
    }
}

/// Returns `true` when verbose `INFO` diagnostic logging is active.
pub fn is_debug_log_enabled() -> bool {
    DEBUG_LOG_ENABLED.load(Ordering::Relaxed)
}

/// Returns the number of log lines dropped due to full async channel backpressure.
pub fn dropped_log_count() -> u64 {
    DROPPED_LOG_COUNT.load(Ordering::Relaxed)
}

/// Returns up to `max_lines` most recent formatted entries from the in-memory flight recorder.
pub fn recent_flight_recorder_lines(max_lines: usize) -> Vec<String> {
    if max_lines == 0 {
        return Vec::new();
    }
    let ring = FLIGHT_RECORDER
        .get_or_init(|| Mutex::new(VecDeque::with_capacity(FLIGHT_RECORDER_CAPACITY)))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    collect_tail(&ring, max_lines)
}

pub(crate) fn recent_flight_recorder_lines_nonblocking(max_lines: usize) -> Vec<String> {
    if max_lines == 0 {
        return Vec::new();
    }
    let Ok(ring) = FLIGHT_RECORDER
        .get_or_init(|| Mutex::new(VecDeque::with_capacity(FLIGHT_RECORDER_CAPACITY)))
        .try_lock()
    else {
        return Vec::new();
    };
    collect_tail(&ring, max_lines)
}

fn collect_tail(ring: &VecDeque<String>, max_lines: usize) -> Vec<String> {
    let skip = ring.len().saturating_sub(max_lines);
    ring.iter().skip(skip).cloned().collect()
}

/// Logs an informational diagnostic line to `%TEMP%\rune-mac-shell.log` (no-op unless verbose
/// debug logging is enabled, preventing unnecessary disk writes while idle in Release builds).
pub fn log_info(message: impl AsRef<str>) {
    if !DEBUG_LOG_ENABLED.load(Ordering::Relaxed) {
        return;
    }
    dispatch_log("INFO", message.as_ref(), false);
}

/// Unconditionally records a structured state-transition event into the in-memory flight recorder
/// and queues it asynchronously to `%TEMP%\rune-mac-shell.log` once initialized.
pub fn log_event(category: &str, message: impl AsRef<str>) {
    let clean_cat = sanitize_single_line(category);
    let level = if clean_cat.is_empty() {
        "EVENT".to_string()
    } else {
        format!("EVENT:{clean_cat}")
    };
    dispatch_log(&level, message.as_ref(), true);
}

/// Logs a warning line to both the in-memory flight recorder and `%TEMP%\rune-mac-shell.log`.
pub fn log_warn(message: impl AsRef<str>) {
    dispatch_log("WARN", message.as_ref(), true);
}

/// Logs an error line to both the in-memory flight recorder and `%TEMP%\rune-mac-shell.log`
/// (falls back to synchronous append if the async queue is saturated).
pub fn log_error(message: impl AsRef<str>) {
    let line = format_structured_line("ERROR", message.as_ref());
    push_flight_recorder(line.clone());
    if !LOGGER_INITIALIZED.load(Ordering::Acquire) {
        return;
    }
    let sender = worker_sender();
    if sender.try_send(LogMsg::Line(line.clone())).is_err() {
        DROPPED_LOG_COUNT.fetch_add(1, Ordering::Relaxed);
        let _ = append_line_sync(&log_file_path(), &line);
    }
}

/// Flushes queued asynchronous log lines to disk (bounded wait up to 500 ms).
pub fn flush_shell_logger() {
    if !LOGGER_INITIALIZED.load(Ordering::Acquire) {
        return;
    }
    let signal = Arc::new(FlushSignal::new());
    let sender = worker_sender();
    let deadline = Instant::now() + Duration::from_millis(FLUSH_TIMEOUT_MS);
    let mut msg = LogMsg::Flush(Arc::clone(&signal));
    loop {
        match sender.try_send(msg) {
            Ok(()) => {
                signal.wait_timeout(deadline.saturating_duration_since(Instant::now()));
                break;
            }
            Err(TrySendError::Full(returned)) => {
                if Instant::now() >= deadline {
                    break;
                }
                msg = returned;
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(TrySendError::Disconnected(_)) => break,
        }
    }
}

/// Moves a non-empty `log_path` to `prev_path` so the previous session's log survives restart.
pub fn rotate_previous_log_at(log_path: &Path, prev_path: &Path) -> std::io::Result<()> {
    let Ok(meta) = fs::metadata(log_path) else {
        return Ok(());
    };
    if meta.len() == 0 {
        let _ = fs::remove_file(log_path);
        return Ok(());
    }
    if let Some(parent) = prev_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let _ = fs::remove_file(prev_path);
    if fs::rename(log_path, prev_path).is_err() {
        fs::copy(log_path, prev_path)?;
        let _ = OpenOptions::new().write(true).truncate(true).open(log_path);
    }
    Ok(())
}

/// Rotates `base_path` into `.1.log`, `.2.log`, ... up to `max_backups`.
pub fn rotate_size_backups_at(base_path: &Path, max_backups: usize) -> std::io::Result<()> {
    if max_backups == 0 {
        let _ = fs::remove_file(base_path);
        return Ok(());
    }
    let oldest = backup_path_for(base_path, max_backups);
    let _ = fs::remove_file(oldest);
    for idx in (1..max_backups).rev() {
        let src = backup_path_for(base_path, idx);
        let dst = backup_path_for(base_path, idx + 1);
        if src.exists() {
            let _ = fs::remove_file(&dst);
            let _ = fs::rename(src, dst);
        }
    }
    if base_path.exists() {
        let first = backup_path_for(base_path, 1);
        let _ = fs::remove_file(&first);
        if fs::rename(base_path, &first).is_err() {
            fs::copy(base_path, &first)?;
            let _ = OpenOptions::new().write(true).truncate(true).open(base_path);
        }
    }
    Ok(())
}

fn backup_path_for(base: &Path, idx: usize) -> PathBuf {
    let stem = base.file_stem().and_then(|s| s.to_str()).unwrap_or("log");
    let ext = base.extension().and_then(|s| s.to_str());
    let name = match ext {
        Some(e) if !e.is_empty() => format!("{stem}.{idx}.{e}"),
        _ => format!("{stem}.{idx}"),
    };
    base.with_file_name(name)
}

fn sanitize_single_line(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\r' | '\n' => out.push(' '),
            '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn format_structured_line(level: &str, message: &str) -> String {
    let st = unsafe { GetLocalTime() };
    let pid = std::process::id();
    let tid = unsafe { GetCurrentThreadId() };
    let clean = sanitize_single_line(message);
    format!(
        "[{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}] [pid={pid}] [tid={tid}] [{level}] {clean}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, st.wMilliseconds
    )
}

fn push_flight_recorder(line: String) {
    let mut ring = FLIGHT_RECORDER
        .get_or_init(|| Mutex::new(VecDeque::with_capacity(FLIGHT_RECORDER_CAPACITY)))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if ring.len() >= FLIGHT_RECORDER_CAPACITY {
        ring.pop_front();
    }
    ring.push_back(line);
}

fn dispatch_log(level: &str, message: &str, record_in_ring: bool) {
    let line = format_structured_line(level, message);
    if record_in_ring {
        push_flight_recorder(line.clone());
    }
    if !LOGGER_INITIALIZED.load(Ordering::Acquire) {
        return;
    }
    if worker_sender().try_send(LogMsg::Line(line)).is_err() {
        DROPPED_LOG_COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

fn worker_sender() -> &'static SyncSender<LogMsg> {
    ASYNC_SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<LogMsg>(ASYNC_CHANNEL_CAPACITY);
        let _ = std::thread::Builder::new()
            .name("shell-win32-logger".into())
            .spawn(move || run_logger_worker(rx));
        tx
    })
}

fn append_line_sync(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())?;
    file.write_all(b"\n")?;
    file.flush()
}

struct RollingLogWriter {
    base_path: PathBuf,
    max_bytes: u64,
    max_backups: usize,
    current_bytes: u64,
    file: Option<File>,
}

impl RollingLogWriter {
    fn new(base_path: PathBuf, max_bytes: u64, max_backups: usize) -> Self {
        Self {
            base_path,
            max_bytes: max_bytes.max(128),
            max_backups,
            current_bytes: 0,
            file: None,
        }
    }

    fn rotate_session(&mut self, log_path: &Path, prev_path: &Path) {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
        }
        self.base_path = log_path.to_path_buf();
        self.current_bytes = 0;
        let _ = rotate_previous_log_at(log_path, prev_path);
        for idx in 1..=self.max_backups {
            let _ = fs::remove_file(backup_path_for(log_path, idx));
        }
    }

    fn write_line(&mut self, line: &str) -> std::io::Result<()> {
        let needed = (line.len() as u64).saturating_add(1);
        if self.file.is_none()
            && let Ok(meta) = fs::metadata(&self.base_path)
        {
            self.current_bytes = meta.len();
        }
        if self.current_bytes > 0 && self.current_bytes.saturating_add(needed) > self.max_bytes {
            if let Some(mut f) = self.file.take() {
                let _ = f.flush();
            }
            rotate_size_backups_at(&self.base_path, self.max_backups)?;
            self.current_bytes = 0;
        }
        if self.file.is_none() {
            if let Some(parent) = self.base_path.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent)?;
            }
            let f = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.base_path)?;
            self.current_bytes = f.metadata().map(|m| m.len()).unwrap_or(0);
            self.file = Some(f);
        }
        if let Some(ref mut f) = self.file {
            f.write_all(line.as_bytes())?;
            f.write_all(b"\n")?;
            self.current_bytes = self.current_bytes.saturating_add(needed);
        }
        Ok(())
    }

    fn flush(&mut self) {
        if let Some(ref mut f) = self.file {
            let _ = f.flush();
        }
    }
}

fn process_log_msg(writer: &mut RollingLogWriter, msg: LogMsg) -> bool {
    match msg {
        LogMsg::Line(text) => {
            let _ = writer.write_line(&text);
            true
        }
        LogMsg::RotateSession {
            log_path,
            prev_path,
        } => {
            writer.rotate_session(&log_path, &prev_path);
            false
        }
        LogMsg::Flush(signal) => {
            writer.flush();
            signal.notify();
            false
        }
    }
}

fn run_logger_worker(rx: mpsc::Receiver<LogMsg>) {
    let mut writer = RollingLogWriter::new(log_file_path(), MAX_LOG_FILE_BYTES, MAX_SIZE_BACKUPS);
    while let Ok(first) = rx.recv() {
        let mut need_flush = process_log_msg(&mut writer, first);
        while let Ok(next) = rx.try_recv() {
            if process_log_msg(&mut writer, next) {
                need_flush = true;
            }
        }
        if need_flush {
            writer.flush();
        }
    }
    writer.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logger_paths_point_to_temp_files() {
        assert_eq!(
            log_file_path().file_name().and_then(|s| s.to_str()),
            Some("rune-mac-shell.log")
        );
        assert_eq!(
            previous_log_file_path().file_name().and_then(|s| s.to_str()),
            Some("rune-mac-shell.prev.log")
        );
        assert_eq!(
            diagnostic_bundle_path().file_name().and_then(|s| s.to_str()),
            Some("rune-mac-shell-diag.txt")
        );
    }

    #[test]
    fn sanitize_and_flight_recorder_capacity_bounded() {
        assert_eq!(sanitize_single_line("line1\r\nline2\tok\x07"), "line1  line2 ok");
        let base_tag = format!("flight_cap_test_{}", std::process::id());
        for i in 0..(FLIGHT_RECORDER_CAPACITY + 25) {
            push_flight_recorder(format!("{base_tag}_{i}"));
        }
        let all = recent_flight_recorder_lines(FLIGHT_RECORDER_CAPACITY + 100);
        assert!(all.len() <= FLIGHT_RECORDER_CAPACITY);
        assert!(!all.iter().any(|l| l == &format!("{base_tag}_0")));
        assert!(all.iter().any(|l| l.contains(&format!("{base_tag}_{}", FLIGHT_RECORDER_CAPACITY + 24))));
    }

    #[test]
    fn rolling_log_writer_rotates_size_backups_and_previous_session() {
        let dir = std::env::temp_dir().join(format!("shell_win32_logger_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("rune-mac-shell.log");
        let prev_path = dir.join("rune-mac-shell.prev.log");

        let mut writer = RollingLogWriter::new(log_path.clone(), 160, 2);
        for i in 0..8 {
            writer.write_line(&format!("payload_line_{i}_0123456789abcdef0123456789abcdef")).unwrap();
        }
        writer.flush();
        assert!(backup_path_for(&log_path, 1).exists());
        assert!(backup_path_for(&log_path, 2).exists());
        assert!(!backup_path_for(&log_path, 3).exists());

        writer.rotate_session(&log_path, &prev_path);
        assert!(prev_path.exists());
        assert!(!backup_path_for(&log_path, 1).exists());
        writer.write_line("fresh_session_line").unwrap();
        writer.flush();
        assert_eq!(fs::read_to_string(&log_path).unwrap().trim(), "fresh_session_line");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn async_channel_flush_signal_persists_queued_lines() {
        let dir = std::env::temp_dir().join(format!(
            "shell_win32_logger_async_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("async.log");
        let (tx, rx) = mpsc::sync_channel::<LogMsg>(16);
        let worker_path = log_path.clone();
        let handle = std::thread::spawn(move || {
            let mut writer = RollingLogWriter::new(worker_path, 4096, 1);
            while let Ok(msg) = rx.recv() {
                if process_log_msg(&mut writer, msg) {
                    writer.flush();
                }
            }
            writer.flush();
        });
        tx.send(LogMsg::Line("async_one".into())).unwrap();
        tx.send(LogMsg::Line("async_two".into())).unwrap();
        let sig = Arc::new(FlushSignal::new());
        tx.send(LogMsg::Flush(Arc::clone(&sig))).unwrap();
        sig.wait_timeout(Duration::from_millis(500));
        let content = fs::read_to_string(&log_path).unwrap();
        assert!(content.contains("async_one"));
        assert!(content.contains("async_two"));
        drop(tx);
        let _ = handle.join();
        let _ = fs::remove_dir_all(&dir);
    }
}
