//! Pure-Rust binary protocol and Win11 26200 `SHELLTRAYDATA` parser for the
//! read-only `tray_tap.dll` IPC channel.
//!
//! Every struct offset, magic value, length limit, and signed 4-byte handle
//! extension rule here is byte-locked to `openspec/changes/tray-readonly-tap/design.md`
//! (D2 / D3 / D4) so `tray-tap-dll` and `shell-win32` stay 1:1 aligned.

use std::fmt;

// ---------------------------------------------------------------------------
// Shared-memory / Pipe / Event names & protocol constants
// ---------------------------------------------------------------------------

/// Named file-mapping holding the currently active [`TrayTapActive`] pointer.
pub const TRAY_TAP_ACTIVE_SHM_NAME: &str = "Local\\RuneMacShellTrayTapActive";

/// Exported `WH_GETMESSAGE` entry point symbol inside `tray_tap.dll`.
pub const TRAY_TAP_HOOK_EXPORT_NAME: &str = "tray_tap_getmsg_proc";

/// Registered window message posted by the DLL Watchdog to detach the subclass
/// synchronously on the `Shell_TrayWnd` UI thread.
pub const TRAY_TAP_DETACH_MSG_NAME: &str = "RuneMacShell.TrayTap.Detach.v1";

/// Magic for [`TrayTapActive`] (`*b"RTPA"`, `0x4150_5452` LE).
pub const TRAY_TAP_ACTIVE_MAGIC: u32 = u32::from_le_bytes(*b"RTPA");
/// Magic for [`TrayTapSharedConfig`] (`*b"RTPC"`, `0x4350_5452` LE).
pub const TRAY_TAP_CONFIG_MAGIC: u32 = u32::from_le_bytes(*b"RTPC");
/// Magic for binary NamedPipe IPC frames (`*b"RTAP"`, `0x5041_5452` LE).
pub const TRAY_TAP_IPC_MAGIC: u32 = u32::from_le_bytes(*b"RTAP");

/// Shared-memory structure version (`1`).
pub const TRAY_TAP_SHM_VERSION: u32 = 1;
/// NamedPipe binary IPC protocol version (`1`).
pub const TRAY_TAP_PROTOCOL_VERSION: u16 = 1;

/// Win11 / Windows `SHELLTRAYDATA::dwMagic` constant (`0x34753423`).
pub const TRAY_TAP_SHELL_MAGIC: u32 = 0x3475_3423;
/// Minimum `WM_COPYDATA::cbData` length for a valid `SHELLTRAYDATA` header.
pub const TRAY_TAP_SHELL_MIN_BYTES: usize = 40;

/// Fixed NamedPipe frame header size in bytes.
pub const TAP_FRAME_HEADER_LEN: usize = 16;
/// Fixed payload length of [`TapFrame::Hello`].
pub const TAP_HELLO_PAYLOAD_LEN: usize = 20;
/// Fixed prefix length of [`TapFrame::NotifyIcon`] before the variable tail.
pub const TAP_NOTIFY_ICON_FIXED_LEN: usize = 64;
/// Fixed payload length of [`TapFrame::Detached`].
pub const TAP_DETACHED_PAYLOAD_LEN: usize = 4;

/// Hard upper bound (`256 KiB`) on any IPC frame payload length.
pub const MAX_IPC_PAYLOAD_LEN: u32 = 262_144;
/// Maximum UTF-8 byte length of `szTip` in IPC frames.
pub const MAX_TIP_UTF8_LEN: usize = 512;
/// Maximum UTF-8 byte length of `szInfo` in IPC frames.
pub const MAX_INFO_UTF8_LEN: usize = 1024;
/// Maximum UTF-8 byte length of `szInfoTitle` in IPC frames.
pub const MAX_INFO_TITLE_UTF8_LEN: usize = 256;
/// Maximum RGBA icon width/height in pixels carried over IPC.
pub const MAX_ICON_DIM: u16 = 64;
/// Maximum RGBA pixel byte length (`64 * 64 * 4 = 16_384`).
pub const MAX_ICON_RGBA_LEN: usize = (MAX_ICON_DIM as usize) * (MAX_ICON_DIM as usize) * 4;

/// `Hello::dll_abi_flags` bit 0: dual-background `DrawIconEx` RGBA extraction enabled.
pub const TAP_ABI_FLAG_DUAL_BG_RGBA: u32 = 0x1;
/// `Hello::dll_abi_flags` bit 1: Watchdog deterministic unload thread active.
pub const TAP_ABI_FLAG_WATCHDOG: u32 = 0x2;

/// `Shell_NotifyIconW` message identifiers.
pub const TAP_NIM_ADD: u32 = 0;
pub const TAP_NIM_MODIFY: u32 = 1;
pub const TAP_NIM_DELETE: u32 = 2;
pub const TAP_NIM_SETFOCUS: u32 = 3;
pub const TAP_NIM_SETVERSION: u32 = 4;

/// `NOTIFYICONDATAW::uFlags` bitmask constants.
pub const TAP_NIF_MESSAGE: u32 = 0x0000_0001;
pub const TAP_NIF_ICON: u32 = 0x0000_0002;
pub const TAP_NIF_TIP: u32 = 0x0000_0004;
pub const TAP_NIF_STATE: u32 = 0x0000_0008;
pub const TAP_NIF_INFO: u32 = 0x0000_0010;
pub const TAP_NIF_GUID: u32 = 0x0000_0020;
pub const TAP_NIF_REALTIME: u32 = 0x0000_0040;
pub const TAP_NIF_SHOWTIP: u32 = 0x0000_0080;

/// `NOTIFYICONDATAW::dwState` bitmask constants.
pub const TAP_NIS_HIDDEN: u32 = 0x0000_0001;
pub const TAP_NIS_SHAREDICON: u32 = 0x0000_0002;

/// Per-host shared-memory configuration object name.
pub fn tray_tap_config_shm_name(host_pid: u32) -> String {
    format!("Local\\RuneMacShellTrayTapCfg_{host_pid}")
}

/// Per-host NamedPipe path (`\\.\pipe\rune-mac-shell-tray-tap-<host_pid>`).
pub fn tray_tap_pipe_name(host_pid: u32) -> String {
    format!(r"\\.\pipe\rune-mac-shell-tray-tap-{host_pid}")
}

/// Per-host manual-reset stop event name (`Local\RuneMacShellTrayTapStop_<host_pid>`).
pub fn tray_tap_stop_event_name(host_pid: u32) -> String {
    format!("Local\\RuneMacShellTrayTapStop_{host_pid}")
}

// ---------------------------------------------------------------------------
// Shared-memory layouts (byte-exact #[repr(C)], zero implicit padding)
// ---------------------------------------------------------------------------

/// Active host pointer written to `Local\RuneMacShellTrayTapActive` (32 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayTapActive {
    /// Must equal [`TRAY_TAP_ACTIVE_MAGIC`] (`*b"RTPA"`).
    pub magic: u32,
    /// Must equal [`TRAY_TAP_SHM_VERSION`] (`1`).
    pub version: u32,
    /// Host `shell-app` process ID.
    pub host_pid: u32,
    /// Reserved for natural 8-byte alignment; must be `0`.
    pub reserved: u32,
    /// Target `Shell_TrayWnd` raw handle (`hwnd.0 as usize as u64`).
    pub target_hwnd: u64,
    /// Monotonically increasing host attach sequence number.
    pub seq: u64,
}

impl TrayTapActive {
    /// Creates a new valid active pointer record.
    pub const fn new(host_pid: u32, target_hwnd: u64, seq: u64) -> Self {
        Self {
            magic: TRAY_TAP_ACTIVE_MAGIC,
            version: TRAY_TAP_SHM_VERSION,
            host_pid,
            reserved: 0,
            target_hwnd,
            seq,
        }
    }

    /// Returns whether header magic, version, and core identifiers are valid.
    pub const fn is_valid(&self) -> bool {
        self.magic == TRAY_TAP_ACTIVE_MAGIC
            && self.version == TRAY_TAP_SHM_VERSION
            && self.reserved == 0
            && self.host_pid != 0
            && self.target_hwnd != 0
    }
}

/// Per-host configuration written to `Local\RuneMacShellTrayTapCfg_<host_pid>` (536 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayTapSharedConfig {
    /// Must equal [`TRAY_TAP_CONFIG_MAGIC`] (`*b"RTPC"`).
    pub magic: u32,
    /// Must equal [`TRAY_TAP_SHM_VERSION`] (`1`).
    pub version: u32,
    /// Host `shell-app` process ID.
    pub host_pid: u32,
    /// Reserved for natural 8-byte alignment; must be `0`.
    pub reserved: u32,
    /// Target `Shell_TrayWnd` raw handle (`hwnd.0 as usize as u64`).
    pub target_hwnd: u64,
    /// NUL-terminated UTF-16LE pipe name.
    pub pipe_name: [u16; 128],
    /// NUL-terminated UTF-16LE stop event name.
    pub stop_event_name: [u16; 128],
}

impl TrayTapSharedConfig {
    /// Builds a validated configuration block for `host_pid` and `target_hwnd`.
    pub fn new(
        host_pid: u32,
        target_hwnd: u64,
        pipe_name: &str,
        stop_event_name: &str,
    ) -> Result<Self, TapCodecError> {
        Ok(Self {
            magic: TRAY_TAP_CONFIG_MAGIC,
            version: TRAY_TAP_SHM_VERSION,
            host_pid,
            reserved: 0,
            target_hwnd,
            pipe_name: encode_utf16_fixed(pipe_name)?,
            stop_event_name: encode_utf16_fixed(stop_event_name)?,
        })
    }

    /// Decodes the UTF-16LE NUL-terminated pipe name.
    pub fn pipe_name_string(&self) -> String {
        decode_utf16_nul(&self.pipe_name)
    }

    /// Decodes the UTF-16LE NUL-terminated stop event name.
    pub fn stop_event_name_string(&self) -> String {
        decode_utf16_nul(&self.stop_event_name)
    }

    /// Returns whether header magic, version, and target fields are valid.
    pub const fn is_valid(&self) -> bool {
        self.magic == TRAY_TAP_CONFIG_MAGIC
            && self.version == TRAY_TAP_SHM_VERSION
            && self.reserved == 0
            && self.host_pid != 0
            && self.target_hwnd != 0
    }
}

const _: () = assert!(std::mem::size_of::<TrayTapActive>() == 32);
const _: () = assert!(std::mem::size_of::<TrayTapSharedConfig>() == 536);
const _: () = assert!(std::mem::offset_of!(TrayTapActive, target_hwnd) == 16);
const _: () = assert!(std::mem::offset_of!(TrayTapActive, seq) == 24);
const _: () = assert!(std::mem::offset_of!(TrayTapSharedConfig, target_hwnd) == 16);
const _: () = assert!(std::mem::offset_of!(TrayTapSharedConfig, pipe_name) == 24);
const _: () = assert!(std::mem::offset_of!(TrayTapSharedConfig, stop_event_name) == 280);

// ---------------------------------------------------------------------------
// Win11 26200 x64 SHELLTRAYDATA parser
// ---------------------------------------------------------------------------

/// Parsed Win11 26200 `SHELLTRAYDATA` (`WM_COPYDATA` with `dwData == 1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRawShellTrayData {
    pub dw_message: u32,
    pub cb_size: u32,
    /// Sign-extended 4-byte `HWND`.
    pub owner_hwnd: isize,
    pub uid: u32,
    pub u_flags: u32,
    pub u_callback_message: u32,
    /// Sign-extended 4-byte `HICON` (NEVER call `DestroyIcon` on this handle).
    pub hicon: isize,
    pub tip: String,
    pub dw_state: u32,
    pub dw_state_mask: u32,
    pub info: String,
    pub u_timeout_or_version: u32,
    pub info_title: String,
    pub dw_info_flags: u32,
    /// Validated 16-byte Windows `GUID` (present only when `NIF_GUID` is set and non-zero).
    pub guid_bytes: Option<[u8; 16]>,
    /// Optional sign-extended 4-byte `hBalloonIcon` (NEVER call `DestroyIcon`).
    pub balloon_hicon: Option<isize>,
}

/// Sign-extends a 4-byte serialized Win32 handle (`HWND`/`HICON`) into `isize`.
#[inline]
pub fn sign_extend_win32_handle32(raw: u32) -> isize {
    raw as i32 as isize
}

/// Parses raw `WM_COPYDATA` payload bytes for Win11 26200 `SHELLTRAYDATA`.
///
/// Returns `None` if `bytes.len() < 40` or `dwMagic != 0x34753423`.
pub fn parse_raw_shell_tray_data(bytes: &[u8]) -> Option<ParsedRawShellTrayData> {
    if bytes.len() < TRAY_TAP_SHELL_MIN_BYTES {
        return None;
    }

    let dw_magic = read_u32_le(bytes, 0)?;
    if dw_magic != TRAY_TAP_SHELL_MAGIC {
        return None;
    }

    let dw_message = read_u32_le(bytes, 4)?;
    let cb_size = read_u32_le(bytes, 8)?;
    let owner_hwnd = sign_extend_win32_handle32(read_u32_le(bytes, 12)?);
    let uid = read_u32_le(bytes, 16)?;
    let u_flags = read_u32_le(bytes, 20)?;
    let u_callback_message = read_u32_le(bytes, 24)?;
    let hicon = sign_extend_win32_handle32(read_u32_le(bytes, 28)?);

    let tip = if bytes.len() >= 288 && (u_flags & TAP_NIF_TIP) != 0 {
        decode_utf16le_bytes_nul(&bytes[32..288])
    } else {
        String::new()
    };

    let dw_state = if bytes.len() >= 292 {
        read_u32_le(bytes, 288).unwrap_or(0)
    } else {
        0
    };
    let dw_state_mask = if bytes.len() >= 296 {
        read_u32_le(bytes, 292).unwrap_or(0)
    } else {
        0
    };

    let info = if bytes.len() >= 808 && (u_flags & TAP_NIF_INFO) != 0 {
        decode_utf16le_bytes_nul(&bytes[296..808])
    } else {
        String::new()
    };

    let u_timeout_or_version = if bytes.len() >= 812 {
        read_u32_le(bytes, 808).unwrap_or(0)
    } else {
        0
    };

    let info_title = if bytes.len() >= 940 && (u_flags & TAP_NIF_INFO) != 0 {
        decode_utf16le_bytes_nul(&bytes[812..940])
    } else {
        String::new()
    };

    let dw_info_flags = if bytes.len() >= 944 {
        read_u32_le(bytes, 940).unwrap_or(0)
    } else {
        0
    };

    let guid_bytes = if bytes.len() >= 960 && (u_flags & TAP_NIF_GUID) != 0 {
        let mut raw = [0u8; 16];
        raw.copy_from_slice(&bytes[944..960]);
        if raw.iter().any(|&b| b != 0) {
            Some(raw)
        } else {
            None
        }
    } else {
        None
    };

    let balloon_hicon = if bytes.len() >= 964 {
        let raw = read_u32_le(bytes, 960).unwrap_or(0);
        if raw != 0 {
            Some(sign_extend_win32_handle32(raw))
        } else {
            None
        }
    } else {
        None
    };

    Some(ParsedRawShellTrayData {
        dw_message,
        cb_size,
        owner_hwnd,
        uid,
        u_flags,
        u_callback_message,
        hicon,
        tip,
        dw_state,
        dw_state_mask,
        info,
        u_timeout_or_version,
        info_title,
        dw_info_flags,
        guid_bytes,
        balloon_hicon,
    })
}

/// Converts raw Windows memory-layout `GUID` bytes into `windows::core::GUID`.
#[inline]
pub fn guid_from_windows_bytes(bytes: &[u8; 16]) -> windows::core::GUID {
    windows::core::GUID {
        data1: u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        data2: u16::from_le_bytes([bytes[4], bytes[5]]),
        data3: u16::from_le_bytes([bytes[6], bytes[7]]),
        data4: [
            bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15],
        ],
    }
}

// ---------------------------------------------------------------------------
// Binary NamedPipe IPC Frame Codec (D4)
// ---------------------------------------------------------------------------

/// IPC frame kind tag (`u16` in frame header).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum TapFrameKind {
    Hello = 1,
    NotifyIcon = 2,
    Detached = 3,
}

impl TapFrameKind {
    pub fn from_u16(raw: u16) -> Result<Self, TapCodecError> {
        match raw {
            1 => Ok(Self::Hello),
            2 => Ok(Self::NotifyIcon),
            3 => Ok(Self::Detached),
            other => Err(TapCodecError::InvalidFrameKind(other)),
        }
    }
}

/// Decoded 16-byte IPC frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TapFrameHeader {
    pub version: u16,
    pub kind: TapFrameKind,
    pub payload_len: u32,
    pub seq: u32,
}

/// Handshake payload sent immediately after `tray_tap.dll` attaches to `Shell_TrayWnd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TapHello {
    pub explorer_pid: u32,
    pub tray_tid: u32,
    pub tray_hwnd: i64,
    pub dll_abi_flags: u32,
}

/// Straight-alpha RGBA8888 icon pixels extracted in-process inside `explorer.exe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TapIconRgba {
    pub width: u16,
    pub height: u16,
    /// Straight-alpha RGBA8888 bytes (`width * height * 4`).
    pub pixels: Vec<u8>,
}

/// Observed `Shell_NotifyIconW` event payload (`kind = 2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TapNotifyIcon {
    pub dw_message: u32,
    pub uid: u32,
    pub owner_hwnd: i64,
    pub u_flags: u32,
    pub u_callback_message: u32,
    pub dw_state: u32,
    pub dw_state_mask: u32,
    pub u_timeout_or_version: u32,
    pub dw_info_flags: u32,
    pub guid_bytes: Option<[u8; 16]>,
    pub tip: String,
    pub info: String,
    pub info_title: String,
    pub icon_rgba: Option<TapIconRgba>,
}

/// Reason reported in a [`TapFrame::Detached`] frame (`kind = 3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum TapDetachReason {
    HostStopEvent = 0,
    HostProcessExited = 1,
    TrayWindowDestroyed = 2,
    PipeError = 3,
    SubclassFailed = 4,
}

impl TapDetachReason {
    pub fn from_u32(raw: u32) -> Result<Self, TapCodecError> {
        match raw {
            0 => Ok(Self::HostStopEvent),
            1 => Ok(Self::HostProcessExited),
            2 => Ok(Self::TrayWindowDestroyed),
            3 => Ok(Self::PipeError),
            4 => Ok(Self::SubclassFailed),
            other => Err(TapCodecError::InvalidDetachReason(other)),
        }
    }
}

/// Decoded IPC frame payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TapFrame {
    Hello(TapHello),
    NotifyIcon(TapNotifyIcon),
    Detached(TapDetachReason),
}

impl TapFrame {
    pub const fn kind(&self) -> TapFrameKind {
        match self {
            Self::Hello(_) => TapFrameKind::Hello,
            Self::NotifyIcon(_) => TapFrameKind::NotifyIcon,
            Self::Detached(_) => TapFrameKind::Detached,
        }
    }
}

/// Error returned while encoding or decoding `tray-readonly-tap` protocol structures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TapCodecError {
    BadMagic(u32),
    UnsupportedVersion(u16),
    InvalidFrameKind(u16),
    PayloadTooLarge(u32),
    InvalidHeaderLength(usize),
    InvalidPayloadLength { expected: usize, actual: usize },
    UnexpectedEof,
    TrailingBytes(usize),
    InvalidFlagByte { field: &'static str, value: u8 },
    NonZeroReserved(u16),
    FieldTooLong { field: &'static str, len: usize, max: usize },
    InvalidUtf8(&'static str),
    InvalidIconDimensions { width: u16, height: u16 },
    InvalidRgbaLength { expected: usize, actual: usize },
    InvalidDetachReason(u32),
    StringTooLongForFixedUtf16 { max_code_units: usize },
}

impl fmt::Display for TapCodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic(m) => write!(f, "invalid tap frame magic 0x{m:08X}"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported tap protocol version {v}"),
            Self::InvalidFrameKind(k) => write!(f, "unknown tap frame kind {k}"),
            Self::PayloadTooLarge(n) => {
                write!(f, "tap payload length {n} exceeds limit {MAX_IPC_PAYLOAD_LEN}")
            }
            Self::InvalidHeaderLength(n) => {
                write!(f, "invalid tap header length {n} (expected {TAP_FRAME_HEADER_LEN})")
            }
            Self::InvalidPayloadLength { expected, actual } => {
                write!(f, "invalid tap payload length {actual} (expected {expected})")
            }
            Self::UnexpectedEof => write!(f, "truncated tap frame payload"),
            Self::TrailingBytes(n) => write!(f, "tap frame has {n} trailing garbage bytes"),
            Self::InvalidFlagByte { field, value } => {
                write!(f, "invalid boolean flag byte {field}={value}")
            }
            Self::NonZeroReserved(v) => write!(f, "non-zero reserved field 0x{v:04X}"),
            Self::FieldTooLong { field, len, max } => {
                write!(f, "tap field {field} length {len} exceeds max {max}")
            }
            Self::InvalidUtf8(field) => write!(f, "tap field {field} contains invalid UTF-8"),
            Self::InvalidIconDimensions { width, height } => {
                write!(f, "invalid tap icon dimensions {width}x{height}")
            }
            Self::InvalidRgbaLength { expected, actual } => {
                write!(f, "invalid tap RGBA length {actual} (expected {expected})")
            }
            Self::InvalidDetachReason(r) => write!(f, "unknown tap detach reason {r}"),
            Self::StringTooLongForFixedUtf16 { max_code_units } => write!(
                f,
                "string exceeds fixed UTF-16 buffer capacity ({max_code_units} code units)"
            ),
        }
    }
}

impl std::error::Error for TapCodecError {}

/// Decodes and validates the 16-byte IPC frame header.
pub fn decode_tap_frame_header(header_bytes: &[u8]) -> Result<TapFrameHeader, TapCodecError> {
    if header_bytes.len() != TAP_FRAME_HEADER_LEN {
        return Err(TapCodecError::InvalidHeaderLength(header_bytes.len()));
    }
    let magic = u32::from_le_bytes(header_bytes[0..4].try_into().unwrap());
    if magic != TRAY_TAP_IPC_MAGIC {
        return Err(TapCodecError::BadMagic(magic));
    }
    let version = u16::from_le_bytes(header_bytes[4..6].try_into().unwrap());
    if version != TRAY_TAP_PROTOCOL_VERSION {
        return Err(TapCodecError::UnsupportedVersion(version));
    }
    let kind = TapFrameKind::from_u16(u16::from_le_bytes(header_bytes[6..8].try_into().unwrap()))?;
    let payload_len = u32::from_le_bytes(header_bytes[8..12].try_into().unwrap());
    if payload_len > MAX_IPC_PAYLOAD_LEN {
        return Err(TapCodecError::PayloadTooLarge(payload_len));
    }
    let seq = u32::from_le_bytes(header_bytes[12..16].try_into().unwrap());
    Ok(TapFrameHeader {
        version,
        kind,
        payload_len,
        seq,
    })
}

/// Decodes the payload slice according to a previously validated [`TapFrameHeader`].
pub fn decode_tap_frame_payload(
    header: &TapFrameHeader,
    payload: &[u8],
) -> Result<TapFrame, TapCodecError> {
    if payload.len() != header.payload_len as usize {
        return Err(TapCodecError::InvalidPayloadLength {
            expected: header.payload_len as usize,
            actual: payload.len(),
        });
    }

    match header.kind {
        TapFrameKind::Hello => decode_hello_payload(payload).map(TapFrame::Hello),
        TapFrameKind::NotifyIcon => decode_notify_icon_payload(payload).map(TapFrame::NotifyIcon),
        TapFrameKind::Detached => decode_detached_payload(payload).map(TapFrame::Detached),
    }
}

/// Decodes a complete `[16-byte header | payload]` buffer.
pub fn decode_tap_frame(bytes: &[u8]) -> Result<(TapFrameHeader, TapFrame), TapCodecError> {
    if bytes.len() < TAP_FRAME_HEADER_LEN {
        return Err(TapCodecError::UnexpectedEof);
    }
    let header = decode_tap_frame_header(&bytes[..TAP_FRAME_HEADER_LEN])?;
    let body = &bytes[TAP_FRAME_HEADER_LEN..];
    let frame = decode_tap_frame_payload(&header, body)?;
    Ok((header, frame))
}

/// Encodes a [`TapFrame`] with its 16-byte wire header.
pub fn encode_tap_frame(seq: u32, frame: &TapFrame) -> Result<Vec<u8>, TapCodecError> {
    let mut payload = Vec::new();
    match frame {
        TapFrame::Hello(hello) => {
            payload.reserve_exact(TAP_HELLO_PAYLOAD_LEN);
            payload.extend_from_slice(&hello.explorer_pid.to_le_bytes());
            payload.extend_from_slice(&hello.tray_tid.to_le_bytes());
            payload.extend_from_slice(&hello.tray_hwnd.to_le_bytes());
            payload.extend_from_slice(&hello.dll_abi_flags.to_le_bytes());
        }
        TapFrame::NotifyIcon(ev) => {
            encode_notify_icon_payload(ev, &mut payload)?;
        }
        TapFrame::Detached(reason) => {
            payload.reserve_exact(TAP_DETACHED_PAYLOAD_LEN);
            payload.extend_from_slice(&(*reason as u32).to_le_bytes());
        }
    }

    let payload_len = u32::try_from(payload.len())
        .map_err(|_| TapCodecError::PayloadTooLarge(u32::MAX))?;
    if payload_len > MAX_IPC_PAYLOAD_LEN {
        return Err(TapCodecError::PayloadTooLarge(payload_len));
    }

    let mut out = Vec::with_capacity(TAP_FRAME_HEADER_LEN + payload.len());
    out.extend_from_slice(&TRAY_TAP_IPC_MAGIC.to_le_bytes());
    out.extend_from_slice(&TRAY_TAP_PROTOCOL_VERSION.to_le_bytes());
    out.extend_from_slice(&(frame.kind() as u16).to_le_bytes());
    out.extend_from_slice(&payload_len.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

fn decode_hello_payload(payload: &[u8]) -> Result<TapHello, TapCodecError> {
    if payload.len() != TAP_HELLO_PAYLOAD_LEN {
        return Err(TapCodecError::InvalidPayloadLength {
            expected: TAP_HELLO_PAYLOAD_LEN,
            actual: payload.len(),
        });
    }
    Ok(TapHello {
        explorer_pid: u32::from_le_bytes(payload[0..4].try_into().unwrap()),
        tray_tid: u32::from_le_bytes(payload[4..8].try_into().unwrap()),
        tray_hwnd: i64::from_le_bytes(payload[8..16].try_into().unwrap()),
        dll_abi_flags: u32::from_le_bytes(payload[16..20].try_into().unwrap()),
    })
}

fn decode_detached_payload(payload: &[u8]) -> Result<TapDetachReason, TapCodecError> {
    if payload.len() != TAP_DETACHED_PAYLOAD_LEN {
        return Err(TapCodecError::InvalidPayloadLength {
            expected: TAP_DETACHED_PAYLOAD_LEN,
            actual: payload.len(),
        });
    }
    let raw = u32::from_le_bytes(payload[0..4].try_into().unwrap());
    TapDetachReason::from_u32(raw)
}

fn encode_notify_icon_payload(ev: &TapNotifyIcon, out: &mut Vec<u8>) -> Result<(), TapCodecError> {
    if ev.tip.len() > MAX_TIP_UTF8_LEN {
        return Err(TapCodecError::FieldTooLong {
            field: "tip",
            len: ev.tip.len(),
            max: MAX_TIP_UTF8_LEN,
        });
    }
    if ev.info.len() > MAX_INFO_UTF8_LEN {
        return Err(TapCodecError::FieldTooLong {
            field: "info",
            len: ev.info.len(),
            max: MAX_INFO_UTF8_LEN,
        });
    }
    if ev.info_title.len() > MAX_INFO_TITLE_UTF8_LEN {
        return Err(TapCodecError::FieldTooLong {
            field: "info_title",
            len: ev.info_title.len(),
            max: MAX_INFO_TITLE_UTF8_LEN,
        });
    }

    let (has_icon_rgba, icon_w, icon_h, rgba_slice): (u8, u16, u16, &[u8]) =
        match ev.icon_rgba.as_ref() {
            None => (0, 0, 0, &[]),
            Some(icon) => {
                if icon.width == 0
                    || icon.height == 0
                    || icon.width > MAX_ICON_DIM
                    || icon.height > MAX_ICON_DIM
                {
                    return Err(TapCodecError::InvalidIconDimensions {
                        width: icon.width,
                        height: icon.height,
                    });
                }
                let expected = (icon.width as usize) * (icon.height as usize) * 4;
                if icon.pixels.len() != expected || expected > MAX_ICON_RGBA_LEN {
                    return Err(TapCodecError::InvalidRgbaLength {
                        expected,
                        actual: icon.pixels.len(),
                    });
                }
                (1, icon.width, icon.height, icon.pixels.as_slice())
            }
        };

    let (has_guid, guid_bytes) = match ev.guid_bytes {
        Some(g) => (1u8, g),
        None => (0u8, [0u8; 16]),
    };

    out.reserve(
        TAP_NOTIFY_ICON_FIXED_LEN
            + 2
            + ev.tip.len()
            + 2
            + ev.info.len()
            + 2
            + ev.info_title.len()
            + 4
            + rgba_slice.len(),
    );
    out.extend_from_slice(&ev.dw_message.to_le_bytes());
    out.extend_from_slice(&ev.uid.to_le_bytes());
    out.extend_from_slice(&ev.owner_hwnd.to_le_bytes());
    out.extend_from_slice(&ev.u_flags.to_le_bytes());
    out.extend_from_slice(&ev.u_callback_message.to_le_bytes());
    out.extend_from_slice(&ev.dw_state.to_le_bytes());
    out.extend_from_slice(&ev.dw_state_mask.to_le_bytes());
    out.extend_from_slice(&ev.u_timeout_or_version.to_le_bytes());
    out.extend_from_slice(&ev.dw_info_flags.to_le_bytes());
    out.push(has_guid);
    out.push(has_icon_rgba);
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&guid_bytes);
    out.extend_from_slice(&icon_w.to_le_bytes());
    out.extend_from_slice(&icon_h.to_le_bytes());

    out.extend_from_slice(&(ev.tip.len() as u16).to_le_bytes());
    out.extend_from_slice(ev.tip.as_bytes());
    out.extend_from_slice(&(ev.info.len() as u16).to_le_bytes());
    out.extend_from_slice(ev.info.as_bytes());
    out.extend_from_slice(&(ev.info_title.len() as u16).to_le_bytes());
    out.extend_from_slice(ev.info_title.as_bytes());
    out.extend_from_slice(&(rgba_slice.len() as u32).to_le_bytes());
    out.extend_from_slice(rgba_slice);
    Ok(())
}

fn decode_notify_icon_payload(payload: &[u8]) -> Result<TapNotifyIcon, TapCodecError> {
    if payload.len() < TAP_NOTIFY_ICON_FIXED_LEN {
        return Err(TapCodecError::UnexpectedEof);
    }

    let dw_message = u32::from_le_bytes(payload[0..4].try_into().unwrap());
    let uid = u32::from_le_bytes(payload[4..8].try_into().unwrap());
    let owner_hwnd = i64::from_le_bytes(payload[8..16].try_into().unwrap());
    let u_flags = u32::from_le_bytes(payload[16..20].try_into().unwrap());
    let u_callback_message = u32::from_le_bytes(payload[20..24].try_into().unwrap());
    let dw_state = u32::from_le_bytes(payload[24..28].try_into().unwrap());
    let dw_state_mask = u32::from_le_bytes(payload[28..32].try_into().unwrap());
    let u_timeout_or_version = u32::from_le_bytes(payload[32..36].try_into().unwrap());
    let dw_info_flags = u32::from_le_bytes(payload[36..40].try_into().unwrap());

    let has_guid = payload[40];
    if has_guid > 1 {
        return Err(TapCodecError::InvalidFlagByte {
            field: "has_guid",
            value: has_guid,
        });
    }
    let has_icon_rgba = payload[41];
    if has_icon_rgba > 1 {
        return Err(TapCodecError::InvalidFlagByte {
            field: "has_icon_rgba",
            value: has_icon_rgba,
        });
    }
    let reserved = u16::from_le_bytes(payload[42..44].try_into().unwrap());
    if reserved != 0 {
        return Err(TapCodecError::NonZeroReserved(reserved));
    }

    let mut raw_guid = [0u8; 16];
    raw_guid.copy_from_slice(&payload[44..60]);
    let guid_bytes = if has_guid == 1 { Some(raw_guid) } else { None };

    let icon_width = u16::from_le_bytes(payload[60..62].try_into().unwrap());
    let icon_height = u16::from_le_bytes(payload[62..64].try_into().unwrap());

    let mut cursor = TAP_NOTIFY_ICON_FIXED_LEN;
    let tip = read_utf8_u16_len(payload, &mut cursor, "tip", MAX_TIP_UTF8_LEN)?;
    let info = read_utf8_u16_len(payload, &mut cursor, "info", MAX_INFO_UTF8_LEN)?;
    let info_title = read_utf8_u16_len(
        payload,
        &mut cursor,
        "info_title",
        MAX_INFO_TITLE_UTF8_LEN,
    )?;

    let rgba_len = read_u32_cursor(payload, &mut cursor)? as usize;
    let rgba_end = cursor
        .checked_add(rgba_len)
        .ok_or(TapCodecError::UnexpectedEof)?;
    if rgba_end > payload.len() {
        return Err(TapCodecError::UnexpectedEof);
    }
    let rgba_bytes = &payload[cursor..rgba_end];
    cursor = rgba_end;

    if cursor != payload.len() {
        return Err(TapCodecError::TrailingBytes(payload.len() - cursor));
    }

    let icon_rgba = if has_icon_rgba == 0 {
        if icon_width != 0 || icon_height != 0 {
            return Err(TapCodecError::InvalidIconDimensions {
                width: icon_width,
                height: icon_height,
            });
        }
        if rgba_len != 0 {
            return Err(TapCodecError::InvalidRgbaLength {
                expected: 0,
                actual: rgba_len,
            });
        }
        None
    } else {
        if icon_width == 0
            || icon_height == 0
            || icon_width > MAX_ICON_DIM
            || icon_height > MAX_ICON_DIM
        {
            return Err(TapCodecError::InvalidIconDimensions {
                width: icon_width,
                height: icon_height,
            });
        }
        let expected = (icon_width as usize) * (icon_height as usize) * 4;
        if rgba_len != expected || rgba_len > MAX_ICON_RGBA_LEN {
            return Err(TapCodecError::InvalidRgbaLength {
                expected,
                actual: rgba_len,
            });
        }
        Some(TapIconRgba {
            width: icon_width,
            height: icon_height,
            pixels: rgba_bytes.to_vec(),
        })
    };

    Ok(TapNotifyIcon {
        dw_message,
        uid,
        owner_hwnd,
        u_flags,
        u_callback_message,
        dw_state,
        dw_state_mask,
        u_timeout_or_version,
        dw_info_flags,
        guid_bytes,
        tip,
        info,
        info_title,
        icon_rgba,
    })
}

// ---------------------------------------------------------------------------
// Low-level UTF-16 & cursor helpers
// ---------------------------------------------------------------------------

/// Encodes `text` into a fixed-size NUL-terminated UTF-16 buffer.
pub fn encode_utf16_fixed<const N: usize>(text: &str) -> Result<[u16; N], TapCodecError> {
    let mut buf = [0u16; N];
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() + 1 > N {
        return Err(TapCodecError::StringTooLongForFixedUtf16 {
            max_code_units: N.saturating_sub(1),
        });
    }
    buf[..units.len()].copy_from_slice(&units);
    Ok(buf)
}

/// Decodes a NUL-terminated UTF-16 slice into a `String`.
pub fn decode_utf16_nul(units: &[u16]) -> String {
    let len = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..len])
}

fn decode_utf16le_bytes_nul(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for &[lo, hi] in bytes.as_chunks::<2>().0 {
        let code = u16::from_le_bytes([lo, hi]);
        if code == 0 {
            break;
        }
        units.push(code);
    }
    String::from_utf16_lossy(&units)
}

#[inline]
fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice = bytes.get(offset..end)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
fn read_u16_cursor(bytes: &[u8], cursor: &mut usize) -> Result<u16, TapCodecError> {
    let end = cursor.checked_add(2).ok_or(TapCodecError::UnexpectedEof)?;
    let slice = bytes.get(*cursor..end).ok_or(TapCodecError::UnexpectedEof)?;
    *cursor = end;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

#[inline]
fn read_u32_cursor(bytes: &[u8], cursor: &mut usize) -> Result<u32, TapCodecError> {
    let end = cursor.checked_add(4).ok_or(TapCodecError::UnexpectedEof)?;
    let slice = bytes.get(*cursor..end).ok_or(TapCodecError::UnexpectedEof)?;
    *cursor = end;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_utf8_u16_len(
    bytes: &[u8],
    cursor: &mut usize,
    field: &'static str,
    max_len: usize,
) -> Result<String, TapCodecError> {
    let len = read_u16_cursor(bytes, cursor)? as usize;
    if len > max_len {
        return Err(TapCodecError::FieldTooLong {
            field,
            len,
            max: max_len,
        });
    }
    let end = cursor.checked_add(len).ok_or(TapCodecError::UnexpectedEof)?;
    let slice = bytes.get(*cursor..end).ok_or(TapCodecError::UnexpectedEof)?;
    *cursor = end;
    std::str::from_utf8(slice)
        .map(str::to_owned)
        .map_err(|_| TapCodecError::InvalidUtf8(field))
}

// ---------------------------------------------------------------------------
// Unit tests (Task 2.1: Win11 26200 SHELLTRAYDATA + SHM + IPC codec)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn write_u32(buf: &mut [u8], offset: usize, value: u32) {
        buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn write_utf16(buf: &mut [u8], offset: usize, max_bytes: usize, text: &str) {
        let end = offset + max_bytes;
        buf[offset..end].fill(0);
        let mut cur = offset;
        for unit in text.encode_utf16() {
            if cur + 2 > end - 2 {
                break;
            }
            buf[cur..cur + 2].copy_from_slice(&unit.to_le_bytes());
            cur += 2;
        }
    }

    #[test]
    fn shared_memory_structs_match_byte_exact_layout_and_names() {
        assert_eq!(std::mem::size_of::<TrayTapActive>(), 32);
        assert_eq!(std::mem::size_of::<TrayTapSharedConfig>(), 536);

        let active = TrayTapActive::new(12345, 0x0000_0000_0012_0340, 7);
        assert!(active.is_valid());
        assert_eq!(active.magic, 0x4150_5452);

        let pipe = tray_tap_pipe_name(12345);
        let stop = tray_tap_stop_event_name(12345);
        assert_eq!(pipe, r"\\.\pipe\rune-mac-shell-tray-tap-12345");
        assert_eq!(stop, r"Local\RuneMacShellTrayTapStop_12345");
        assert_eq!(
            tray_tap_config_shm_name(12345),
            r"Local\RuneMacShellTrayTapCfg_12345"
        );

        let cfg = TrayTapSharedConfig::new(12345, 0x0012_0340, &pipe, &stop).unwrap();
        assert!(cfg.is_valid());
        assert_eq!(cfg.magic, 0x4350_5452);
        assert_eq!(cfg.pipe_name_string(), pipe);
        assert_eq!(cfg.stop_event_name_string(), stop);
    }

    #[test]
    fn parse_win11_26200_shelltraydata_full_fixture_with_sign_extended_handles_guid_and_balloon() {
        let mut raw = vec![0u8; 964];
        write_u32(&mut raw, 0, TRAY_TAP_SHELL_MAGIC);
        write_u32(&mut raw, 4, TAP_NIM_MODIFY);
        write_u32(&mut raw, 8, 960);
        // High-bit-set 4-byte handle -> must sign-extend on x64 (`0xFFFF_FFFF_8001_2340`).
        write_u32(&mut raw, 12, 0x8001_2340);
        write_u32(&mut raw, 16, 42);
        let flags = TAP_NIF_MESSAGE
            | TAP_NIF_ICON
            | TAP_NIF_TIP
            | TAP_NIF_STATE
            | TAP_NIF_INFO
            | TAP_NIF_GUID;
        write_u32(&mut raw, 20, flags);
        write_u32(&mut raw, 24, 0x0401);
        write_u32(&mut raw, 28, 0x9ABC_0010);
        write_utf16(&mut raw, 32, 256, "微信 - 有新消息");
        write_u32(&mut raw, 288, TAP_NIS_HIDDEN);
        write_u32(&mut raw, 292, TAP_NIS_HIDDEN | TAP_NIS_SHAREDICON);
        write_utf16(&mut raw, 296, 512, "收到一条来自张三的消息");
        write_u32(&mut raw, 808, 4);
        write_utf16(&mut raw, 812, 128, "微信通知");
        write_u32(&mut raw, 940, 0x0000_0001); // NIIF_INFO
        let guid = [
            0x78, 0x56, 0x34, 0x12, 0x34, 0x12, 0x78, 0x56, 0x9A, 0xBC, 0xDE, 0xF0, 0x11, 0x22,
            0x33, 0x44,
        ];
        raw[944..960].copy_from_slice(&guid);
        write_u32(&mut raw, 960, 0xF000_1234);

        let parsed = parse_raw_shell_tray_data(&raw).expect("valid Win11 26200 SHELLTRAYDATA");
        assert_eq!(parsed.dw_message, TAP_NIM_MODIFY);
        assert_eq!(parsed.cb_size, 960);
        assert_eq!(parsed.owner_hwnd, 0x8001_2340u32 as i32 as isize);
        assert!(parsed.owner_hwnd < 0, "4-byte handle must be sign-extended");
        assert_eq!(parsed.uid, 42);
        assert_eq!(parsed.u_flags, flags);
        assert_eq!(parsed.u_callback_message, 0x0401);
        assert_eq!(parsed.hicon, 0x9ABC_0010u32 as i32 as isize);
        assert_eq!(parsed.tip, "微信 - 有新消息");
        assert_eq!(parsed.dw_state, TAP_NIS_HIDDEN);
        assert_eq!(parsed.dw_state_mask, TAP_NIS_HIDDEN | TAP_NIS_SHAREDICON);
        assert_eq!(parsed.info, "收到一条来自张三的消息");
        assert_eq!(parsed.u_timeout_or_version, 4);
        assert_eq!(parsed.info_title, "微信通知");
        assert_eq!(parsed.dw_info_flags, 0x0000_0001);
        assert_eq!(parsed.guid_bytes, Some(guid));
        assert_eq!(
            parsed.balloon_hicon,
            Some(0xF000_1234u32 as i32 as isize)
        );

        let win_guid = guid_from_windows_bytes(&guid);
        assert_eq!(win_guid.data1, 0x1234_5678);
        assert_eq!(win_guid.data2, 0x1234);
        assert_eq!(win_guid.data3, 0x5678);
        assert_eq!(win_guid.data4, [0x9A, 0xBC, 0xDE, 0xF0, 0x11, 0x22, 0x33, 0x44]);
    }

    #[test]
    fn parse_shelltraydata_rejects_bad_magic_and_short_buffers_and_zero_guid() {
        // Short buffer (< 40 bytes)
        assert!(parse_raw_shell_tray_data(&[0u8; 39]).is_none());

        // Wrong magic
        let mut bad = vec![0u8; 960];
        write_u32(&mut bad, 0, 0xDEAD_BEEF);
        assert!(parse_raw_shell_tray_data(&bad).is_none());

        // Minimal 40-byte NIM_DELETE packet
        let mut min_pkt = vec![0u8; 40];
        write_u32(&mut min_pkt, 0, TRAY_TAP_SHELL_MAGIC);
        write_u32(&mut min_pkt, 4, TAP_NIM_DELETE);
        write_u32(&mut min_pkt, 8, 956);
        write_u32(&mut min_pkt, 12, 0x0004_0506);
        write_u32(&mut min_pkt, 16, 7);
        let parsed_min = parse_raw_shell_tray_data(&min_pkt).expect("minimal 40B packet valid");
        assert_eq!(parsed_min.dw_message, TAP_NIM_DELETE);
        assert_eq!(parsed_min.owner_hwnd, 0x0004_0506);
        assert_eq!(parsed_min.uid, 7);
        assert!(parsed_min.tip.is_empty());
        assert!(parsed_min.guid_bytes.is_none());
        assert!(parsed_min.balloon_hicon.is_none());

        // NIF_GUID set with all-zero GUID bytes -> treated as None
        let mut zero_guid = vec![0u8; 960];
        write_u32(&mut zero_guid, 0, TRAY_TAP_SHELL_MAGIC);
        write_u32(&mut zero_guid, 4, TAP_NIM_ADD);
        write_u32(&mut zero_guid, 20, TAP_NIF_GUID | TAP_NIF_INFO);
        // Empty szInfo with NIF_INFO -> represents balloon withdrawal
        let parsed_zero = parse_raw_shell_tray_data(&zero_guid).expect("valid packet");
        assert!(parsed_zero.guid_bytes.is_none());
        assert_eq!(parsed_zero.info, "");
        assert_eq!(parsed_zero.info_title, "");
    }

    #[test]
    fn ipc_roundtrip_hello_notify_icon_and_detached() {
        // 1. Hello
        let hello = TapFrame::Hello(TapHello {
            explorer_pid: 4321,
            tray_tid: 8765,
            tray_hwnd: 0x0001_00A0,
            dll_abi_flags: TAP_ABI_FLAG_DUAL_BG_RGBA | TAP_ABI_FLAG_WATCHDOG,
        });
        let wire = encode_tap_frame(1, &hello).unwrap();
        assert_eq!(&wire[0..4], b"RTAP");
        assert_eq!(wire.len(), TAP_FRAME_HEADER_LEN + TAP_HELLO_PAYLOAD_LEN);
        let (hdr, decoded) = decode_tap_frame(&wire).unwrap();
        assert_eq!(hdr.seq, 1);
        assert_eq!(hdr.version, 1);
        assert_eq!(decoded, hello);

        // 2. NotifyIcon with icon RGBA + GUID + balloon
        let pixels = vec![0x11, 0x22, 0x33, 0xFF, 0x44, 0x55, 0x66, 0x80, 0, 0, 0, 0, 255, 255, 255, 255];
        let notify = TapFrame::NotifyIcon(TapNotifyIcon {
            dw_message: TAP_NIM_MODIFY,
            uid: 100,
            owner_hwnd: -0x7FFF_DC00,
            u_flags: TAP_NIF_MESSAGE | TAP_NIF_ICON | TAP_NIF_TIP | TAP_NIF_INFO | TAP_NIF_GUID,
            u_callback_message: 0x0401,
            dw_state: 0,
            dw_state_mask: TAP_NIS_HIDDEN,
            u_timeout_or_version: 4,
            dw_info_flags: 1,
            guid_bytes: Some([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]),
            tip: "Clash Verge".into(),
            info: "代理已开启".into(),
            info_title: "Clash".into(),
            icon_rgba: Some(TapIconRgba {
                width: 2,
                height: 2,
                pixels,
            }),
        });
        let wire2 = encode_tap_frame(2, &notify).unwrap();
        let (hdr2, decoded2) = decode_tap_frame(&wire2).unwrap();
        assert_eq!(hdr2.seq, 2);
        assert_eq!(decoded2, notify);

        // 3. Detached
        let detached = TapFrame::Detached(TapDetachReason::TrayWindowDestroyed);
        let wire3 = encode_tap_frame(3, &detached).unwrap();
        assert_eq!(wire3.len(), TAP_FRAME_HEADER_LEN + TAP_DETACHED_PAYLOAD_LEN);
        let (hdr3, decoded3) = decode_tap_frame(&wire3).unwrap();
        assert_eq!(hdr3.seq, 3);
        assert_eq!(decoded3, detached);
    }

    #[test]
    fn ipc_decoder_rejects_malformed_oversized_and_trailing_frames() {
        // Bad magic
        let mut wire = encode_tap_frame(1, &TapFrame::Detached(TapDetachReason::HostStopEvent)).unwrap();
        wire[0] = b'X';
        assert!(matches!(decode_tap_frame(&wire), Err(TapCodecError::BadMagic(_))));

        // Bad version
        let mut wire = encode_tap_frame(1, &TapFrame::Detached(TapDetachReason::HostStopEvent)).unwrap();
        wire[4..6].copy_from_slice(&2u16.to_le_bytes());
        assert_eq!(decode_tap_frame(&wire), Err(TapCodecError::UnsupportedVersion(2)));

        // Payload len > MAX_IPC_PAYLOAD_LEN
        let mut hdr = [0u8; TAP_FRAME_HEADER_LEN];
        hdr[0..4].copy_from_slice(&TRAY_TAP_IPC_MAGIC.to_le_bytes());
        hdr[4..6].copy_from_slice(&1u16.to_le_bytes());
        hdr[6..8].copy_from_slice(&2u16.to_le_bytes());
        hdr[8..12].copy_from_slice(&(MAX_IPC_PAYLOAD_LEN + 1).to_le_bytes());
        assert_eq!(
            decode_tap_frame_header(&hdr),
            Err(TapCodecError::PayloadTooLarge(MAX_IPC_PAYLOAD_LEN + 1))
        );

        // Trailing garbage byte inside NotifyIcon payload
        let notify = TapFrame::NotifyIcon(TapNotifyIcon {
            dw_message: TAP_NIM_ADD,
            uid: 1,
            owner_hwnd: 0x1000,
            u_flags: TAP_NIF_TIP,
            u_callback_message: 0,
            dw_state: 0,
            dw_state_mask: 0,
            u_timeout_or_version: 0,
            dw_info_flags: 0,
            guid_bytes: None,
            tip: "ok".into(),
            info: String::new(),
            info_title: String::new(),
            icon_rgba: None,
        });
        let mut wire_extra = encode_tap_frame(9, &notify).unwrap();
        wire_extra.push(0xAA);
        let new_len = (wire_extra.len() - TAP_FRAME_HEADER_LEN) as u32;
        wire_extra[8..12].copy_from_slice(&new_len.to_le_bytes());
        assert_eq!(decode_tap_frame(&wire_extra), Err(TapCodecError::TrailingBytes(1)));

        // Non-zero reserved bytes in NotifyIcon
        let mut wire_res = encode_tap_frame(10, &notify).unwrap();
        wire_res[TAP_FRAME_HEADER_LEN + 42..TAP_FRAME_HEADER_LEN + 44]
            .copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(decode_tap_frame(&wire_res), Err(TapCodecError::NonZeroReserved(1)));

        // Mismatched RGBA length
        let mut wire_rgba = encode_tap_frame(11, &notify).unwrap();
        wire_rgba[TAP_FRAME_HEADER_LEN + 41] = 1; // has_icon_rgba = 1
        wire_rgba[TAP_FRAME_HEADER_LEN + 60..TAP_FRAME_HEADER_LEN + 62]
            .copy_from_slice(&16u16.to_le_bytes());
        wire_rgba[TAP_FRAME_HEADER_LEN + 62..TAP_FRAME_HEADER_LEN + 64]
            .copy_from_slice(&16u16.to_le_bytes());
        assert_eq!(
            decode_tap_frame(&wire_rgba),
            Err(TapCodecError::InvalidRgbaLength {
                expected: 16 * 16 * 4,
                actual: 0,
            })
        );
    }
}
