use std::time::Instant;

use windows::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED,
    ERROR_PIPE_NOT_CONNECTED, GetLastError, HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_INBOUND, ReadFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, ResetEvent, WaitForMultipleObjects,
};
use windows::core::HSTRING;

use crate::raii::OwnedHandle;

use super::super::tap_protocol::{
    TAP_FRAME_HEADER_LEN, TapFrame, TapFrameHeader, decode_tap_frame_header,
    decode_tap_frame_payload,
};
use super::client_types::{MAX_WAIT_HANDLES, TRAY_TAP_PIPE_INBOUND_BUFFER_BYTES};
use super::shm_and_owners::OwnerProcessTracker;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tray) enum PipeWaitOutcome {
    Ready,
    Stopped,
    TimedOut,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PipeReadError {
    Stopped,
    TimedOut,
    Eof,
    IoFailed,
}

pub(in crate::tray) fn create_manual_reset_event(name: Option<&str>) -> Option<OwnedHandle> {
    let raw = match name {
        Some(n) => {
            let wide = HSTRING::from(n);
            unsafe { CreateEventW(None, true, false, &wide) }.ok()?
        }
        None => unsafe { CreateEventW(None, true, false, None) }.ok()?,
    };
    OwnedHandle::from_raw(raw)
}

pub(in crate::tray) fn create_tap_named_pipe(pipe_name: &str) -> Option<OwnedHandle> {
    let wide = HSTRING::from(pipe_name);
    let raw = unsafe {
        CreateNamedPipeW(
            &wide,
            PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            1,
            0,
            TRAY_TAP_PIPE_INBOUND_BUFFER_BYTES,
            0,
            None,
        )
    };
    OwnedHandle::from_raw(raw)
}

pub(in crate::tray) fn start_overlapped_connect(
    pipe: HANDLE,
    io_event: HANDLE,
    ov: &mut OVERLAPPED,
) -> Result<bool, u32> {
    *ov = OVERLAPPED::default();
    ov.hEvent = io_event;
    unsafe {
        let _ = ResetEvent(io_event);
    }
    match unsafe { ConnectNamedPipe(pipe, Some(ov)) } {
        Ok(()) => Ok(true),
        Err(_) => {
            let code = unsafe { GetLastError() };
            if code == ERROR_PIPE_CONNECTED {
                Ok(true)
            } else if code == ERROR_IO_PENDING {
                Ok(false)
            } else {
                Err(code.0)
            }
        }
    }
}

/// Stack-scoped RAII guard guaranteeing that any kernel-pending overlapped I/O (`ReadFile` /
/// `ConnectNamedPipe`) is cancelled and drained synchronously via `CancelIoEx` + blocking
/// `GetOverlappedResult(..., true)` before the stack `OVERLAPPED` or destination buffer drops,
/// including on early `Err` return or callback panic unwind.
pub(in crate::tray) struct OverlappedIoGuard {
    pipe: HANDLE,
    ov: *const OVERLAPPED,
    armed: bool,
}

impl OverlappedIoGuard {
    #[inline]
    pub(in crate::tray) fn arm(pipe: HANDLE, ov: &OVERLAPPED) -> Self {
        Self {
            pipe,
            ov: ov as *const OVERLAPPED,
            armed: true,
        }
    }

    #[inline]
    pub(in crate::tray) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for OverlappedIoGuard {
    fn drop(&mut self) {
        if self.armed && !self.ov.is_null() {
            // SAFETY: `self.ov` points to a stack-pinned `OVERLAPPED` outliving this guard.
            cancel_and_drain_overlapped(self.pipe, unsafe { &*self.ov });
            self.armed = false;
        }
    }
}

pub(in crate::tray) fn cancel_and_drain_overlapped(pipe: HANDLE, ov: &OVERLAPPED) {
    unsafe {
        let _ = CancelIoEx(pipe, Some(ov));
        let mut transferred: u32 = 0;
        let _ = GetOverlappedResult(pipe, ov, &mut transferred, true);
    }
}

pub(in crate::tray) fn wait_for_overlapped_connect(
    pipe: HANDLE,
    io_event: HANDLE,
    stop_event: HANDLE,
    ov: &OVERLAPPED,
    deadline: Instant,
) -> PipeWaitOutcome {
    let mut guard = OverlappedIoGuard::arm(pipe, ov);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return PipeWaitOutcome::TimedOut;
        }
        let timeout_ms = remaining.as_millis().min(u32::MAX as u128) as u32;
        let handles = [stop_event, io_event];
        let wait = unsafe { WaitForMultipleObjects(&handles, false, timeout_ms) };
        if wait == WAIT_OBJECT_0 {
            return PipeWaitOutcome::Stopped;
        } else if wait.0 == WAIT_OBJECT_0.0 + 1 {
            let mut transferred: u32 = 0;
            if unsafe { GetOverlappedResult(pipe, ov, &mut transferred, false) }.is_ok() {
                guard.disarm();
                return PipeWaitOutcome::Ready;
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_IO_INCOMPLETE {
                unsafe {
                    let _ = ResetEvent(io_event);
                }
                continue;
            }
            crate::logger::log_warn(format!(
                "tray-tap: GetOverlappedResult failed after io_event (win32_err={})",
                err.0
            ));
            return PipeWaitOutcome::Failed;
        } else if wait == WAIT_TIMEOUT {
            return PipeWaitOutcome::TimedOut;
        } else {
            return PipeWaitOutcome::Failed;
        }
    }
}

const PIPE_READ_CHUNK_BYTES: usize = 8_192;
const PIPE_READ_MAX_RETAINED_CAP: usize = 32_768;

#[derive(Clone, Copy)]
pub(super) struct PipeIoHandles {
    pub(super) pipe: HANDLE,
    pub(super) io_event: HANDLE,
    pub(super) stop_event: HANDLE,
}

fn read_some_interruptible<'cb>(
    handles: PipeIoHandles,
    dst: &mut [u8],
    deadline: Option<Instant>,
    mut owner_tracker: Option<&mut OwnerProcessTracker>,
    mut on_owner_exited: Option<&mut (dyn FnMut(isize, u32) + 'cb)>,
    wait_handles: &mut Vec<HANDLE>,
) -> Result<usize, PipeReadError> {
    if dst.is_empty() {
        return Ok(0);
    }

    let mut ov = OVERLAPPED {
        hEvent: handles.io_event,
        ..Default::default()
    };
    unsafe {
        let _ = ResetEvent(handles.io_event);
    }

    let mut immediate_read: u32 = 0;
    let read_res = unsafe {
        ReadFile(
            handles.pipe,
            Some(dst),
            Some(&mut immediate_read),
            Some(&mut ov),
        )
    };

    let mut io_guard = OverlappedIoGuard::arm(handles.pipe, &ov);

    match read_res {
        Ok(()) => {
            if immediate_read > 0 {
                io_guard.disarm();
                return Ok(immediate_read as usize);
            }
            let mut transferred: u32 = 0;
            if unsafe { GetOverlappedResult(handles.pipe, &ov, &mut transferred, false) }.is_ok() {
                io_guard.disarm();
                return Ok(transferred as usize);
            }
            let syn_err = unsafe { GetLastError() };
            if syn_err != ERROR_IO_INCOMPLETE {
                // `io_guard` drops here and drains any kernel IRP state before returning.
                return Err(PipeReadError::Eof);
            }
        }
        Err(_) => {
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                io_guard.disarm();
                if err == ERROR_BROKEN_PIPE || err == ERROR_PIPE_NOT_CONNECTED {
                    return Err(PipeReadError::Eof);
                }
                return Err(PipeReadError::IoFailed);
            }
        }
    }

    // Wait for pipe completion, stop_event, or (when idle at frame boundary with empty
    // unread buffer) any monitored owner process exiting. `io_guard` cancels and drains
    // the pending IRP on ANY early return or callback panic unwind.
    loop {
        let timeout_ms = match deadline {
            Some(dl) => {
                let rem = dl.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    return Err(PipeReadError::TimedOut);
                }
                rem.as_millis().min(u32::MAX as u128) as u32
            }
            None => INFINITE,
        };

        wait_handles.clear();
        wait_handles.push(handles.stop_event);
        wait_handles.push(handles.io_event);
        if let Some(tracker) = owner_tracker.as_deref() {
            tracker.fill_wait_handles(wait_handles, MAX_WAIT_HANDLES - 2);
        }

        let wait = unsafe { WaitForMultipleObjects(wait_handles, false, timeout_ms) };
        if wait == WAIT_OBJECT_0 {
            return Err(PipeReadError::Stopped);
        } else if wait.0 == WAIT_OBJECT_0.0 + 1 {
            let mut transferred: u32 = 0;
            match unsafe { GetOverlappedResult(handles.pipe, &ov, &mut transferred, false) } {
                Ok(()) => {
                    io_guard.disarm();
                    return Ok(transferred as usize);
                }
                Err(_) => {
                    let ov_err = unsafe { GetLastError() };
                    if ov_err == ERROR_IO_INCOMPLETE {
                        unsafe {
                            let _ = ResetEvent(handles.io_event);
                        }
                        continue;
                    }
                    if ov_err == ERROR_BROKEN_PIPE || ov_err == ERROR_PIPE_NOT_CONNECTED {
                        return Err(PipeReadError::Eof);
                    }
                    return Err(PipeReadError::IoFailed);
                }
            }
        } else if wait == WAIT_TIMEOUT {
            return Err(PipeReadError::TimedOut);
        } else if wait == WAIT_FAILED {
            return Err(PipeReadError::IoFailed);
        } else if let Some(tracker) = owner_tracker.as_deref_mut() {
            // One of the tracked owner process handles became signaled while the
            // pipe read remains pending — reap exited owners and keep waiting.
            let dead = tracker.reap_dead_owners();
            if let Some(cb) = on_owner_exited.as_deref_mut() {
                for (hwnd, pid) in dead {
                    cb(hwnd, pid);
                }
            }
        }
    }
}

/// Buffered reader reducing normal NamedPipe IPC frame reads from 2 `ReadFile` syscalls to 1.
pub(super) struct PipeFrameReader {
    buf: Vec<u8>,
    read_pos: usize,
}

impl PipeFrameReader {
    pub(super) fn new() -> Self {
        Self {
            buf: Vec::with_capacity(PIPE_READ_CHUNK_BYTES),
            read_pos: 0,
        }
    }

    #[inline]
    pub(super) fn unread_slice(&self) -> &[u8] {
        &self.buf[self.read_pos..]
    }

    fn compact(&mut self) {
        if self.read_pos == 0 {
            return;
        }
        let rem = self.unread_slice().len();
        if rem > 0 {
            self.buf.copy_within(self.read_pos.., 0);
        }
        self.buf.truncate(rem);
        self.read_pos = 0;
    }

    fn consume(&mut self, len: usize) {
        self.read_pos = self.read_pos.saturating_add(len).min(self.buf.len());
        if self.read_pos >= self.buf.len() {
            self.buf.clear();
            self.read_pos = 0;
            if self.buf.capacity() > PIPE_READ_MAX_RETAINED_CAP {
                self.buf.shrink_to(PIPE_READ_CHUNK_BYTES);
            }
        }
    }

    fn ensure_buffered<F>(&mut self, min_bytes: usize, mut read_chunk: F) -> Result<(), PipeReadError>
    where
        F: FnMut(&mut [u8], bool) -> Result<usize, PipeReadError>,
    {
        while self.unread_slice().len() < min_bytes {
            if self.read_pos > 0 {
                self.compact();
            }
            let prev_len = self.buf.len();
            let needed = min_bytes.saturating_sub(prev_len);
            let grow = needed.max(PIPE_READ_CHUNK_BYTES);
            self.buf.resize(prev_len + grow, 0);
            let allow_owner_watch = prev_len == 0;
            let got = match read_chunk(&mut self.buf[prev_len..], allow_owner_watch) {
                Ok(n) => n,
                Err(e) => {
                    self.buf.truncate(prev_len);
                    return Err(e);
                }
            };
            if got == 0 {
                self.buf.truncate(prev_len);
                return Err(PipeReadError::Eof);
            }
            self.buf.truncate(prev_len + got);
        }
        Ok(())
    }

    pub(super) fn read_frame_with<F>(
        &mut self,
        mut read_chunk: F,
    ) -> Result<(TapFrameHeader, TapFrame), PipeReadError>
    where
        F: FnMut(&mut [u8], bool) -> Result<usize, PipeReadError>,
    {
        self.ensure_buffered(TAP_FRAME_HEADER_LEN, &mut read_chunk)?;
        let header = match decode_tap_frame_header(&self.unread_slice()[..TAP_FRAME_HEADER_LEN]) {
            Ok(h) => h,
            Err(err) => {
                crate::logger::log_warn(format!("tray-tap: rejected malformed IPC header: {err}"));
                return Err(PipeReadError::IoFailed);
            }
        };

        let total_len = TAP_FRAME_HEADER_LEN + (header.payload_len as usize);
        self.ensure_buffered(total_len, &mut read_chunk)?;

        let frame_res = decode_tap_frame_payload(
            &header,
            &self.unread_slice()[TAP_FRAME_HEADER_LEN..total_len],
        );
        self.consume(total_len);
        match frame_res {
            Ok(frame) => Ok((header, frame)),
            Err(err) => {
                crate::logger::log_warn(format!("tray-tap: rejected malformed IPC payload: {err}"));
                Err(PipeReadError::IoFailed)
            }
        }
    }

    pub(super) fn read_frame<'cb>(
        &mut self,
        handles: PipeIoHandles,
        deadline: Option<Instant>,
        mut owner_tracker: Option<&mut OwnerProcessTracker>,
        mut on_owner_exited: Option<&mut (dyn FnMut(isize, u32) + 'cb)>,
    ) -> Result<(TapFrameHeader, TapFrame), PipeReadError> {
        let mut wait_handles = Vec::with_capacity(MAX_WAIT_HANDLES);
        self.read_frame_with(|dst, allow_owner_watch| {
            let tracker_ref = if allow_owner_watch {
                owner_tracker.as_deref_mut()
            } else {
                None
            };
            let exited_cb = if allow_owner_watch {
                on_owner_exited.as_deref_mut()
            } else {
                None
            };
            read_some_interruptible(
                handles,
                dst,
                deadline,
                tracker_ref,
                exited_cb,
                &mut wait_handles,
            )
        })
    }
}
