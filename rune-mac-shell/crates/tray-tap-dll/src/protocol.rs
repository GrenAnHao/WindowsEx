//! Byte-exact shared-memory layout, Win11 26200 x64 `SHELLTRAYDATA` parser, and binary named-pipe
//! IPC frame codec locked to `openspec/changes/tray-readonly-tap/design.md` (D2–D4).

/// Named file mapping exposing the active host pointer (`TrayTapActive`).
pub const ACTIVE_SHM_NAME: &str = r"Local\RuneMacShellTrayTapActive";
/// Named file mapping prefix for per-host configuration (`Local\RuneMacShellTrayTapCfg_<pid>`).
pub const CONFIG_SHM_PREFIX: &str = r"Local\RuneMacShellTrayTapCfg_";
/// Registered window message used by Watchdog to detach the subclass on `Shell_TrayWnd`'s thread.
pub const DETACH_WINDOW_MSG_NAME: &str = "RuneMacShell.TrayTap.Detach.v1";

/// Shared memory magic for `TrayTapActive` (`"RTPA"` LE = `0x4150_5452`).
pub const ACTIVE_MAGIC: u32 = u32::from_le_bytes(*b"RTPA");
/// Shared memory magic for `TrayTapSharedConfig` (`"RTPC"` LE = `0x4350_5452`).
pub const CONFIG_MAGIC: u32 = u32::from_le_bytes(*b"RTPC");
/// Shared memory schema version.
pub const SHM_VERSION: u32 = 1;

/// Exact size of [`TrayTapActive`] in bytes.
pub const TRAY_TAP_ACTIVE_SIZE: usize = 32;
/// Exact size of [`TrayTapSharedConfig`] in bytes.
pub const TRAY_TAP_CONFIG_SIZE: usize = 536;

/// `WM_COPYDATA (dwData == 1)` `SHELLTRAYDATA` magic value on Windows 11.
pub const SHELL_TRAY_MAGIC: u32 = 0x3475_3423;
/// Minimum valid byte length of `SHELLTRAYDATA` payload (`+0..+40`).
pub const SHELL_TRAY_MIN_LEN: usize = 40;

pub const NIM_ADD: u32 = 0;
pub const NIM_MODIFY: u32 = 1;
pub const NIM_DELETE: u32 = 2;
pub const NIM_SETFOCUS: u32 = 3;
pub const NIM_SETVERSION: u32 = 4;

pub const NIF_MESSAGE: u32 = 0x0001;
pub const NIF_ICON: u32 = 0x0002;
pub const NIF_TIP: u32 = 0x0004;
pub const NIF_STATE: u32 = 0x0008;
pub const NIF_INFO: u32 = 0x0010;
pub const NIF_GUID: u32 = 0x0020;
pub const NIF_REALTIME: u32 = 0x0040;
pub const NIF_SHOWTIP: u32 = 0x0080;

pub const NIS_HIDDEN: u32 = 0x0001;
pub const NIS_SHAREDICON: u32 = 0x0002;

/// Binary named-pipe IPC magic (`"RTAP"` LE, wire bytes `52 54 41 50`).
pub const IPC_MAGIC: u32 = u32::from_le_bytes(*b"RTAP");
/// Binary named-pipe IPC protocol version.
pub const IPC_VERSION: u16 = 1;
/// Fixed header size of every IPC frame in bytes.
pub const IPC_HEADER_LEN: usize = 16;
/// Hard cap on IPC frame payload length (256 KiB).
pub const MAX_IPC_PAYLOAD_LEN: u32 = 262_144;

pub const FRAME_KIND_HELLO: u16 = 1;
pub const FRAME_KIND_NOTIFY_ICON: u16 = 2;
pub const FRAME_KIND_DETACHED: u16 = 3;

pub const HELLO_PAYLOAD_LEN: usize = 20;
pub const NOTIFY_ICON_FIXED_LEN: usize = 64;
pub const DETACHED_PAYLOAD_LEN: usize = 4;

pub const MAX_TIP_UTF8_LEN: usize = 512;
pub const MAX_INFO_UTF8_LEN: usize = 1024;
pub const MAX_INFO_TITLE_UTF8_LEN: usize = 256;
pub const MAX_ICON_DIM: u16 = 64;
pub const MAX_ICON_RGBA_LEN: usize = (MAX_ICON_DIM as usize) * (MAX_ICON_DIM as usize) * 4;

/// `Hello::dll_abi_flags` bit 0: dual-backdrop RGBA icon extraction enabled.
pub const ABI_FLAG_DUAL_BG_RGBA: u32 = 1 << 0;
/// `Hello::dll_abi_flags` bit 1: deterministic Watchdog self-unload active.
pub const ABI_FLAG_WATCHDOG_ACTIVE: u32 = 1 << 1;

/// Shared memory active pointer block (`Local\RuneMacShellTrayTapActive`, 32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayTapActive {
    pub magic: u32,
    pub version: u32,
    pub host_pid: u32,
    pub reserved: u32,
    pub target_hwnd: u64,
    pub seq: u64,
}

const _: () = assert!(std::mem::size_of::<TrayTapActive>() == TRAY_TAP_ACTIVE_SIZE);

impl TrayTapActive {
    /// Decodes and validates a `TrayTapActive` from little-endian shared-memory bytes.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < TRAY_TAP_ACTIVE_SIZE {
            return None;
        }
        let magic = read_u32_le(bytes, 0)?;
        let version = read_u32_le(bytes, 4)?;
        let host_pid = read_u32_le(bytes, 8)?;
        let reserved = read_u32_le(bytes, 12)?;
        let target_hwnd = read_u64_le(bytes, 16)?;
        let seq = read_u64_le(bytes, 24)?;
        if magic != ACTIVE_MAGIC || version != SHM_VERSION || host_pid == 0 || target_hwnd == 0 {
            return None;
        }
        Some(Self {
            magic,
            version,
            host_pid,
            reserved,
            target_hwnd,
            seq,
        })
    }

    /// Serializes `TrayTapActive` into its exact 32-byte little-endian representation.
    pub fn to_bytes(&self) -> [u8; TRAY_TAP_ACTIVE_SIZE] {
        let mut out = [0u8; TRAY_TAP_ACTIVE_SIZE];
        out[0..4].copy_from_slice(&self.magic.to_le_bytes());
        out[4..8].copy_from_slice(&self.version.to_le_bytes());
        out[8..12].copy_from_slice(&self.host_pid.to_le_bytes());
        out[12..16].copy_from_slice(&self.reserved.to_le_bytes());
        out[16..24].copy_from_slice(&self.target_hwnd.to_le_bytes());
        out[24..32].copy_from_slice(&self.seq.to_le_bytes());
        out
    }
}

/// Shared memory per-host config block (`Local\RuneMacShellTrayTapCfg_<host_pid>`, 536 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayTapSharedConfig {
    pub magic: u32,
    pub version: u32,
    pub host_pid: u32,
    pub reserved: u32,
    pub target_hwnd: u64,
    pub pipe_name: [u16; 128],
    pub stop_event_name: [u16; 128],
}

const _: () = assert!(std::mem::size_of::<TrayTapSharedConfig>() == TRAY_TAP_CONFIG_SIZE);

impl TrayTapSharedConfig {
    /// Decodes and validates a `TrayTapSharedConfig` from little-endian shared-memory bytes.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < TRAY_TAP_CONFIG_SIZE {
            return None;
        }
        let magic = read_u32_le(bytes, 0)?;
        let version = read_u32_le(bytes, 4)?;
        let host_pid = read_u32_le(bytes, 8)?;
        let reserved = read_u32_le(bytes, 12)?;
        let target_hwnd = read_u64_le(bytes, 16)?;
        if magic != CONFIG_MAGIC || version != SHM_VERSION || host_pid == 0 || target_hwnd == 0 {
            return None;
        }
        let mut pipe_name = [0u16; 128];
        let mut stop_event_name = [0u16; 128];
        for (i, slot) in pipe_name.iter_mut().enumerate() {
            let off = 24 + i * 2;
            *slot = u16::from_le_bytes([bytes[off], bytes[off + 1]]);
        }
        for (i, slot) in stop_event_name.iter_mut().enumerate() {
            let off = 280 + i * 2;
            *slot = u16::from_le_bytes([bytes[off], bytes[off + 1]]);
        }
        // Guarantee NUL termination within the fixed arrays.
        pipe_name[127] = 0;
        stop_event_name[127] = 0;
        if pipe_name[0] == 0 || stop_event_name[0] == 0 {
            return None;
        }
        Some(Self {
            magic,
            version,
            host_pid,
            reserved,
            target_hwnd,
            pipe_name,
            stop_event_name,
        })
    }

    /// Returns the NUL-terminated UTF-16 slice for `pipe_name` (guaranteed non-empty and ending
    /// with `0u16`).
    pub fn pipe_name_wide_nul(&self) -> Vec<u16> {
        extract_wide_nul(&self.pipe_name)
    }

    /// Returns the NUL-terminated UTF-16 slice for `stop_event_name` (guaranteed non-empty and
    /// ending with `0u16`).
    pub fn stop_event_name_wide_nul(&self) -> Vec<u16> {
        extract_wide_nul(&self.stop_event_name)
    }
}

/// Encodes a Rust `&str` as a NUL-terminated UTF-16 vector for Win32 `PCWSTR` calls.
pub fn encode_wide_nul(s: &str) -> Vec<u16> {
    let mut out: Vec<u16> = s.encode_utf16().collect();
    out.push(0);
    out
}

/// Formats `Local\RuneMacShellTrayTapCfg_<host_pid>` as a NUL-terminated UTF-16 vector.
pub fn format_config_shm_name_wide_nul(host_pid: u32) -> Vec<u16> {
    encode_wide_nul(&format!("{CONFIG_SHM_PREFIX}{host_pid}"))
}

fn extract_wide_nul(buf: &[u16]) -> Vec<u16> {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let mut out = Vec::with_capacity(len + 1);
    out.extend_from_slice(&buf[..len]);
    out.push(0);
    out
}

/// Parsed Win11 26200 x64 `SHELLTRAYDATA` record from `WM_COPYDATA (dwData == 1)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedShellTrayData {
    pub dw_message: u32,
    pub cb_size: u32,
    pub owner_hwnd: i64,
    pub uid: u32,
    pub u_flags: u32,
    pub u_callback_message: u32,
    pub raw_hicon: i64,
    pub tip: String,
    pub dw_state: u32,
    pub dw_state_mask: u32,
    pub info: String,
    pub u_timeout_or_version: u32,
    pub info_title: String,
    pub dw_info_flags: u32,
    pub guid: Option<[u8; 16]>,
    pub raw_balloon_icon: i64,
}

/// Decodes a Win11 26200 x64 `SHELLTRAYDATA` byte slice according to `design.md` D2.
///
/// Returns `None` if `buf.len() < 40` or `dwMagic != 0x34753423`.
pub fn parse_shell_tray_data(buf: &[u8]) -> Option<ParsedShellTrayData> {
    if buf.len() < SHELL_TRAY_MIN_LEN {
        return None;
    }
    let magic = read_u32_le(buf, 0)?;
    if magic != SHELL_TRAY_MAGIC {
        return None;
    }

    let dw_message = read_u32_le(buf, 4)?;
    let cb_size = read_u32_le(buf, 8)?;
    // 4-byte Win32 handles MUST be sign-extended to 64 bits (`u32 as i32 as i64`).
    let owner_hwnd = read_u32_le(buf, 12)? as i32 as i64;
    let uid = read_u32_le(buf, 16)?;
    let u_flags = read_u32_le(buf, 20)?;
    let u_callback_message = read_u32_le(buf, 24)?;
    let raw_hicon = read_u32_le(buf, 28)? as i32 as i64;

    let tip = if (u_flags & NIF_TIP) != 0 && buf.len() >= 288 {
        read_utf16le_nul_capped(buf, 32, 128, MAX_TIP_UTF8_LEN)
    } else if (u_flags & NIF_TIP) != 0 && buf.len() >= 34 {
        let max_units = ((buf.len() - 32) / 2).min(128);
        read_utf16le_nul_capped(buf, 32, max_units, MAX_TIP_UTF8_LEN)
    } else {
        String::new()
    };

    let dw_state = read_u32_le(buf, 288).unwrap_or(0);
    let dw_state_mask = read_u32_le(buf, 292).unwrap_or(0);

    let info = if (u_flags & NIF_INFO) != 0 && buf.len() >= 808 {
        read_utf16le_nul_capped(buf, 296, 256, MAX_INFO_UTF8_LEN)
    } else {
        String::new()
    };

    let u_timeout_or_version = read_u32_le(buf, 808).unwrap_or(0);

    let info_title = if (u_flags & NIF_INFO) != 0 && buf.len() >= 940 {
        read_utf16le_nul_capped(buf, 812, 64, MAX_INFO_TITLE_UTF8_LEN)
    } else {
        String::new()
    };

    let dw_info_flags = read_u32_le(buf, 940).unwrap_or(0);

    let guid = if (u_flags & NIF_GUID) != 0 && buf.len() >= 960 {
        let mut g = [0u8; 16];
        g.copy_from_slice(&buf[944..960]);
        if g.iter().any(|&b| b != 0) {
            Some(g)
        } else {
            None
        }
    } else {
        None
    };

    let raw_balloon_icon = if buf.len() >= 964 {
        read_u32_le(buf, 960).unwrap_or(0) as i32 as i64
    } else {
        0
    };

    Some(ParsedShellTrayData {
        dw_message,
        cb_size,
        owner_hwnd,
        uid,
        u_flags,
        u_callback_message,
        raw_hicon,
        tip,
        dw_state,
        dw_state_mask,
        info,
        u_timeout_or_version,
        info_title,
        dw_info_flags,
        guid,
        raw_balloon_icon,
    })
}

/// Detach reason code sent in a `Detached` IPC frame (`kind = 3`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetachReason {
    HostStopEvent = 0,
    HostProcessExited = 1,
    TrayWindowDestroyed = 2,
    PipeError = 3,
    SubclassFailed = 4,
}

impl DetachReason {
    pub fn from_u32(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::HostStopEvent),
            1 => Some(Self::HostProcessExited),
            2 => Some(Self::TrayWindowDestroyed),
            3 => Some(Self::PipeError),
            4 => Some(Self::SubclassFailed),
            _ => None,
        }
    }
}

/// `Hello` frame payload (`kind = 1`, 20 bytes LE).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TapHello {
    pub explorer_pid: u32,
    pub tray_tid: u32,
    pub tray_hwnd: i64,
    pub dll_abi_flags: u32,
}

/// `NotifyIcon` frame payload (`kind = 2`, 64-byte fixed prefix + variable UTF-8 / RGBA section).
#[derive(Clone, Debug, PartialEq, Eq)]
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
    pub guid: Option<[u8; 16]>,
    pub icon_width: u16,
    pub icon_height: u16,
    pub tip: String,
    pub info: String,
    pub info_title: String,
    pub icon_rgba: Option<Vec<u8>>,
}

impl TapNotifyIcon {
    /// Builds a `TapNotifyIcon` IPC payload from a parsed `SHELLTRAYDATA` plus optional extracted
    /// straight-RGBA icon pixels (`1..=64` on each side).
    pub fn from_parsed(
        parsed: ParsedShellTrayData,
        icon: Option<(u16, u16, Vec<u8>)>,
    ) -> Self {
        let (icon_width, icon_height, icon_rgba) = match icon {
            Some((w, h, rgba))
                if (1..=MAX_ICON_DIM).contains(&w)
                    && (1..=MAX_ICON_DIM).contains(&h)
                    && rgba.len() == (w as usize) * (h as usize) * 4 =>
            {
                (w, h, Some(rgba))
            }
            _ => (0, 0, None),
        };
        Self {
            dw_message: parsed.dw_message,
            uid: parsed.uid,
            owner_hwnd: parsed.owner_hwnd,
            u_flags: parsed.u_flags,
            u_callback_message: parsed.u_callback_message,
            dw_state: parsed.dw_state,
            dw_state_mask: parsed.dw_state_mask,
            u_timeout_or_version: parsed.u_timeout_or_version,
            dw_info_flags: parsed.dw_info_flags,
            guid: parsed.guid,
            icon_width,
            icon_height,
            tip: parsed.tip,
            info: parsed.info,
            info_title: parsed.info_title,
            icon_rgba,
        }
    }
}

/// Typed IPC frame variants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TapFrame {
    Hello(TapHello),
    NotifyIcon(TapNotifyIcon),
    Detached(DetachReason),
}

/// Decoded IPC frame header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    pub magic: u32,
    pub version: u16,
    pub kind: u16,
    pub payload_len: u32,
    pub seq: u32,
}

/// Protocol encoding/decoding error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    TruncatedHeader,
    InvalidMagic,
    UnsupportedVersion,
    UnknownFrameKind,
    PayloadTooLarge,
    PayloadLengthMismatch,
    InvalidBooleanFlag,
    NonZeroReserved,
    FieldTooLong,
    InvalidIconDimensions,
    InvalidUtf8,
    InvalidDetachReason,
    TrailingBytes,
}

/// Encodes a [`TapFrame`] with its 16-byte LE header and monotonic `seq` into wire bytes.
pub fn encode_frame(seq: u32, frame: &TapFrame) -> Result<Vec<u8>, ProtocolError> {
    let mut payload = Vec::new();
    let kind = match frame {
        TapFrame::Hello(h) => {
            payload.reserve_exact(HELLO_PAYLOAD_LEN);
            payload.extend_from_slice(&h.explorer_pid.to_le_bytes());
            payload.extend_from_slice(&h.tray_tid.to_le_bytes());
            payload.extend_from_slice(&h.tray_hwnd.to_le_bytes());
            payload.extend_from_slice(&h.dll_abi_flags.to_le_bytes());
            FRAME_KIND_HELLO
        }
        TapFrame::NotifyIcon(ev) => {
            let tip_bytes = truncate_utf8_bytes(&ev.tip, MAX_TIP_UTF8_LEN);
            let info_bytes = truncate_utf8_bytes(&ev.info, MAX_INFO_UTF8_LEN);
            let title_bytes = truncate_utf8_bytes(&ev.info_title, MAX_INFO_TITLE_UTF8_LEN);

            let (has_icon_rgba, icon_w, icon_h, rgba_slice): (u8, u16, u16, &[u8]) =
                match ev.icon_rgba.as_deref() {
                    Some(rgba) => {
                        let expected = (ev.icon_width as usize)
                            .saturating_mul(ev.icon_height as usize)
                            .saturating_mul(4);
                        if !(1..=MAX_ICON_DIM).contains(&ev.icon_width)
                            || !(1..=MAX_ICON_DIM).contains(&ev.icon_height)
                            || rgba.len() != expected
                            || rgba.len() > MAX_ICON_RGBA_LEN
                        {
                            return Err(ProtocolError::InvalidIconDimensions);
                        }
                        (1, ev.icon_width, ev.icon_height, rgba)
                    }
                    None => (0, 0, 0, &[]),
                };

            let (has_guid, guid_bytes) = match ev.guid {
                Some(g) => (1u8, g),
                None => (0u8, [0u8; 16]),
            };

            let total_payload = NOTIFY_ICON_FIXED_LEN
                + 2
                + tip_bytes.len()
                + 2
                + info_bytes.len()
                + 2
                + title_bytes.len()
                + 4
                + rgba_slice.len();
            payload.reserve_exact(total_payload);

            // Fixed 64-byte prefix (+0..+64).
            payload.extend_from_slice(&ev.dw_message.to_le_bytes());
            payload.extend_from_slice(&ev.uid.to_le_bytes());
            payload.extend_from_slice(&ev.owner_hwnd.to_le_bytes());
            payload.extend_from_slice(&ev.u_flags.to_le_bytes());
            payload.extend_from_slice(&ev.u_callback_message.to_le_bytes());
            payload.extend_from_slice(&ev.dw_state.to_le_bytes());
            payload.extend_from_slice(&ev.dw_state_mask.to_le_bytes());
            payload.extend_from_slice(&ev.u_timeout_or_version.to_le_bytes());
            payload.extend_from_slice(&ev.dw_info_flags.to_le_bytes());
            payload.push(has_guid);
            payload.push(has_icon_rgba);
            payload.extend_from_slice(&0u16.to_le_bytes()); // reserved
            payload.extend_from_slice(&guid_bytes);
            payload.extend_from_slice(&icon_w.to_le_bytes());
            payload.extend_from_slice(&icon_h.to_le_bytes());
            debug_assert_eq!(payload.len(), NOTIFY_ICON_FIXED_LEN);

            // Variable section (+64..).
            payload.extend_from_slice(&(tip_bytes.len() as u16).to_le_bytes());
            payload.extend_from_slice(tip_bytes);
            payload.extend_from_slice(&(info_bytes.len() as u16).to_le_bytes());
            payload.extend_from_slice(info_bytes);
            payload.extend_from_slice(&(title_bytes.len() as u16).to_le_bytes());
            payload.extend_from_slice(title_bytes);
            payload.extend_from_slice(&(rgba_slice.len() as u32).to_le_bytes());
            payload.extend_from_slice(rgba_slice);
            FRAME_KIND_NOTIFY_ICON
        }
        TapFrame::Detached(reason) => {
            payload.reserve_exact(DETACHED_PAYLOAD_LEN);
            payload.extend_from_slice(&(*reason as u32).to_le_bytes());
            FRAME_KIND_DETACHED
        }
    };

    let payload_len = u32::try_from(payload.len()).map_err(|_| ProtocolError::PayloadTooLarge)?;
    if payload_len > MAX_IPC_PAYLOAD_LEN {
        return Err(ProtocolError::PayloadTooLarge);
    }

    let mut out = Vec::with_capacity(IPC_HEADER_LEN + payload.len());
    out.extend_from_slice(&IPC_MAGIC.to_le_bytes());
    out.extend_from_slice(&IPC_VERSION.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&payload_len.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decodes and validates a 16-byte IPC frame header.
pub fn decode_header(bytes: &[u8]) -> Result<FrameHeader, ProtocolError> {
    if bytes.len() < IPC_HEADER_LEN {
        return Err(ProtocolError::TruncatedHeader);
    }
    let magic = read_u32_le(bytes, 0).ok_or(ProtocolError::TruncatedHeader)?;
    if magic != IPC_MAGIC {
        return Err(ProtocolError::InvalidMagic);
    }
    let version = read_u16_le(bytes, 4).ok_or(ProtocolError::TruncatedHeader)?;
    if version != IPC_VERSION {
        return Err(ProtocolError::UnsupportedVersion);
    }
    let kind = read_u16_le(bytes, 6).ok_or(ProtocolError::TruncatedHeader)?;
    if !matches!(
        kind,
        FRAME_KIND_HELLO | FRAME_KIND_NOTIFY_ICON | FRAME_KIND_DETACHED
    ) {
        return Err(ProtocolError::UnknownFrameKind);
    }
    let payload_len = read_u32_le(bytes, 8).ok_or(ProtocolError::TruncatedHeader)?;
    if payload_len > MAX_IPC_PAYLOAD_LEN {
        return Err(ProtocolError::PayloadTooLarge);
    }
    let seq = read_u32_le(bytes, 12).ok_or(ProtocolError::TruncatedHeader)?;
    Ok(FrameHeader {
        magic,
        version,
        kind,
        payload_len,
        seq,
    })
}

/// Decodes a complete wire frame (`header + payload`), rejecting truncation or trailing garbage.
pub fn decode_frame(bytes: &[u8]) -> Result<(FrameHeader, TapFrame), ProtocolError> {
    let header = decode_header(bytes)?;
    let expected_total = IPC_HEADER_LEN + (header.payload_len as usize);
    if bytes.len() != expected_total {
        return Err(ProtocolError::PayloadLengthMismatch);
    }
    let payload = &bytes[IPC_HEADER_LEN..expected_total];
    let frame = decode_payload(header.kind, payload)?;
    Ok((header, frame))
}

/// Decodes a typed frame payload given `kind`. Enforces `cursor == payload.len()`.
pub fn decode_payload(kind: u16, payload: &[u8]) -> Result<TapFrame, ProtocolError> {
    match kind {
        FRAME_KIND_HELLO => {
            if payload.len() != HELLO_PAYLOAD_LEN {
                return Err(ProtocolError::PayloadLengthMismatch);
            }
            Ok(TapFrame::Hello(TapHello {
                explorer_pid: read_u32_le(payload, 0).ok_or(ProtocolError::PayloadLengthMismatch)?,
                tray_tid: read_u32_le(payload, 4).ok_or(ProtocolError::PayloadLengthMismatch)?,
                tray_hwnd: read_i64_le(payload, 8).ok_or(ProtocolError::PayloadLengthMismatch)?,
                dll_abi_flags: read_u32_le(payload, 16)
                    .ok_or(ProtocolError::PayloadLengthMismatch)?,
            }))
        }
        FRAME_KIND_NOTIFY_ICON => {
            if payload.len() < NOTIFY_ICON_FIXED_LEN {
                return Err(ProtocolError::PayloadLengthMismatch);
            }
            let dw_message = read_u32_le(payload, 0).ok_or(ProtocolError::PayloadLengthMismatch)?;
            let uid = read_u32_le(payload, 4).ok_or(ProtocolError::PayloadLengthMismatch)?;
            let owner_hwnd = read_i64_le(payload, 8).ok_or(ProtocolError::PayloadLengthMismatch)?;
            let u_flags = read_u32_le(payload, 16).ok_or(ProtocolError::PayloadLengthMismatch)?;
            let u_callback_message =
                read_u32_le(payload, 20).ok_or(ProtocolError::PayloadLengthMismatch)?;
            let dw_state = read_u32_le(payload, 24).ok_or(ProtocolError::PayloadLengthMismatch)?;
            let dw_state_mask =
                read_u32_le(payload, 28).ok_or(ProtocolError::PayloadLengthMismatch)?;
            let u_timeout_or_version =
                read_u32_le(payload, 32).ok_or(ProtocolError::PayloadLengthMismatch)?;
            let dw_info_flags =
                read_u32_le(payload, 36).ok_or(ProtocolError::PayloadLengthMismatch)?;
            let has_guid = payload[40];
            let has_icon_rgba = payload[41];
            let reserved = read_u16_le(payload, 42).ok_or(ProtocolError::PayloadLengthMismatch)?;
            if has_guid > 1 || has_icon_rgba > 1 {
                return Err(ProtocolError::InvalidBooleanFlag);
            }
            if reserved != 0 {
                return Err(ProtocolError::NonZeroReserved);
            }
            let mut guid_bytes = [0u8; 16];
            guid_bytes.copy_from_slice(&payload[44..60]);
            let guid = if has_guid == 1 {
                Some(guid_bytes)
            } else {
                None
            };
            let icon_width = read_u16_le(payload, 60).ok_or(ProtocolError::PayloadLengthMismatch)?;
            let icon_height =
                read_u16_le(payload, 62).ok_or(ProtocolError::PayloadLengthMismatch)?;

            let mut cursor = NOTIFY_ICON_FIXED_LEN;
            let tip = read_len_prefixed_utf8(payload, &mut cursor, MAX_TIP_UTF8_LEN)?;
            let info = read_len_prefixed_utf8(payload, &mut cursor, MAX_INFO_UTF8_LEN)?;
            let info_title = read_len_prefixed_utf8(payload, &mut cursor, MAX_INFO_TITLE_UTF8_LEN)?;

            let rgba_len =
                read_u32_le(payload, cursor).ok_or(ProtocolError::PayloadLengthMismatch)? as usize;
            cursor += 4;
            if cursor.checked_add(rgba_len).is_none_or(|end| end > payload.len()) {
                return Err(ProtocolError::PayloadLengthMismatch);
            }
            let rgba_slice = &payload[cursor..cursor + rgba_len];
            cursor += rgba_len;
            if cursor != payload.len() {
                return Err(ProtocolError::TrailingBytes);
            }

            let icon_rgba = if has_icon_rgba == 0 {
                if icon_width != 0 || icon_height != 0 || rgba_len != 0 {
                    return Err(ProtocolError::InvalidIconDimensions);
                }
                None
            } else {
                let expected = (icon_width as usize)
                    .saturating_mul(icon_height as usize)
                    .saturating_mul(4);
                if !(1..=MAX_ICON_DIM).contains(&icon_width)
                    || !(1..=MAX_ICON_DIM).contains(&icon_height)
                    || rgba_len != expected
                    || rgba_len > MAX_ICON_RGBA_LEN
                {
                    return Err(ProtocolError::InvalidIconDimensions);
                }
                Some(rgba_slice.to_vec())
            };

            Ok(TapFrame::NotifyIcon(TapNotifyIcon {
                dw_message,
                uid,
                owner_hwnd,
                u_flags,
                u_callback_message,
                dw_state,
                dw_state_mask,
                u_timeout_or_version,
                dw_info_flags,
                guid,
                icon_width,
                icon_height,
                tip,
                info,
                info_title,
                icon_rgba,
            }))
        }
        FRAME_KIND_DETACHED => {
            if payload.len() != DETACHED_PAYLOAD_LEN {
                return Err(ProtocolError::PayloadLengthMismatch);
            }
            let raw = read_u32_le(payload, 0).ok_or(ProtocolError::PayloadLengthMismatch)?;
            let reason = DetachReason::from_u32(raw).ok_or(ProtocolError::InvalidDetachReason)?;
            Ok(TapFrame::Detached(reason))
        }
        _ => Err(ProtocolError::UnknownFrameKind),
    }
}

fn read_len_prefixed_utf8(
    payload: &[u8],
    cursor: &mut usize,
    max_len: usize,
) -> Result<String, ProtocolError> {
    let len = read_u16_le(payload, *cursor).ok_or(ProtocolError::PayloadLengthMismatch)? as usize;
    *cursor += 2;
    if len > max_len {
        return Err(ProtocolError::FieldTooLong);
    }
    let end = cursor
        .checked_add(len)
        .ok_or(ProtocolError::PayloadLengthMismatch)?;
    if end > payload.len() {
        return Err(ProtocolError::PayloadLengthMismatch);
    }
    let s = std::str::from_utf8(&payload[*cursor..end])
        .map_err(|_| ProtocolError::InvalidUtf8)?
        .to_owned();
    *cursor = end;
    Ok(s)
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &[u8] {
    if s.len() <= max_bytes {
        return s.as_bytes();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s.as_bytes()[..end]
}

fn read_utf16le_nul_capped(buf: &[u8], off: usize, max_units: usize, max_utf8: usize) -> String {
    let mut units = Vec::with_capacity(max_units.min(64));
    for i in 0..max_units {
        let p = off + i * 2;
        if p + 1 >= buf.len() {
            break;
        }
        let u = u16::from_le_bytes([buf[p], buf[p + 1]]);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    let s = String::from_utf16_lossy(&units);
    if s.len() <= max_utf8 {
        s
    } else {
        let end = truncate_utf8_bytes(&s, max_utf8).len();
        s[..end].to_owned()
    }
}

#[inline]
fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let end = off.checked_add(2)?;
    let slice = buf.get(off..end)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

#[inline]
fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    let slice = buf.get(off..end)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
fn read_u64_le(buf: &[u8], off: usize) -> Option<u64> {
    let end = off.checked_add(8)?;
    let slice = buf.get(off..end)?;
    Some(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

#[inline]
fn read_i64_le(buf: &[u8], off: usize) -> Option<i64> {
    read_u64_le(buf, off).map(|v| v as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_utf16_le(buf: &mut [u8], off: usize, max_units: usize, text: &str) {
        for (i, u) in text
            .encode_utf16()
            .take(max_units.saturating_sub(1))
            .enumerate()
        {
            let p = off + i * 2;
            buf[p..p + 2].copy_from_slice(&u.to_le_bytes());
        }
    }

    #[test]
    fn shared_memory_structs_match_design_sizes_and_offsets() {
        assert_eq!(std::mem::size_of::<TrayTapActive>(), 32);
        assert_eq!(std::mem::size_of::<TrayTapSharedConfig>(), 536);

        let active = TrayTapActive {
            magic: ACTIVE_MAGIC,
            version: SHM_VERSION,
            host_pid: 12345,
            reserved: 0,
            target_hwnd: 0x0000_0000_0012_0340,
            seq: 7,
        };
        let bytes = active.to_bytes();
        assert_eq!(&bytes[0..4], b"RTPA");
        assert_eq!(TrayTapActive::from_bytes(&bytes), Some(active));

        // Build 536-byte config manually at exact offsets (+0, +4, +8, +12, +16, +24, +280).
        let mut cfg_bytes = vec![0u8; 536];
        cfg_bytes[0..4].copy_from_slice(b"RTPC");
        cfg_bytes[4..8].copy_from_slice(&1u32.to_le_bytes());
        cfg_bytes[8..12].copy_from_slice(&12345u32.to_le_bytes());
        cfg_bytes[16..24].copy_from_slice(&0x0012_0340u64.to_le_bytes());
        write_utf16_le(
            &mut cfg_bytes,
            24,
            128,
            r"\\.\pipe\rune-mac-shell-tray-tap-12345",
        );
        write_utf16_le(
            &mut cfg_bytes,
            280,
            128,
            r"Local\RuneMacShellTrayTapStop_12345",
        );

        let parsed = TrayTapSharedConfig::from_bytes(&cfg_bytes).expect("valid shared config");
        assert_eq!(parsed.host_pid, 12345);
        assert_eq!(parsed.target_hwnd, 0x0012_0340);
        let pipe = String::from_utf16_lossy(
            parsed.pipe_name_wide_nul().strip_suffix(&[0]).unwrap(),
        );
        let stop = String::from_utf16_lossy(
            parsed.stop_event_name_wide_nul().strip_suffix(&[0]).unwrap(),
        );
        assert_eq!(pipe, r"\\.\pipe\rune-mac-shell-tray-tap-12345");
        assert_eq!(stop, r"Local\RuneMacShellTrayTapStop_12345");
    }

    #[test]
    fn parse_win11_26200_shell_tray_data_full_sample_with_sign_extension() {
        let mut buf = vec![0u8; 964];
        buf[0..4].copy_from_slice(&SHELL_TRAY_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&NIM_MODIFY.to_le_bytes());
        buf[8..12].copy_from_slice(&960u32.to_le_bytes());
        // High-bit-set 32-bit HWND and HICON to verify sign extension!
        buf[12..16].copy_from_slice(&0x8001_0002u32.to_le_bytes());
        buf[16..20].copy_from_slice(&42u32.to_le_bytes());
        let flags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_STATE | NIF_INFO | NIF_GUID;
        buf[20..24].copy_from_slice(&flags.to_le_bytes());
        buf[24..28].copy_from_slice(&0x8123u32.to_le_bytes());
        buf[28..32].copy_from_slice(&0x8765_4321u32.to_le_bytes());
        write_utf16_le(&mut buf, 32, 128, "微信 72°C");
        buf[288..292].copy_from_slice(&NIS_HIDDEN.to_le_bytes());
        buf[292..296].copy_from_slice(&(NIS_HIDDEN | NIS_SHAREDICON).to_le_bytes());
        write_utf16_le(&mut buf, 296, 256, "收到一条新消息");
        buf[808..812].copy_from_slice(&4u32.to_le_bytes());
        write_utf16_le(&mut buf, 812, 64, "系统通知");
        buf[940..944].copy_from_slice(&0x0000_0004u32.to_le_bytes());
        let guid = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        buf[944..960].copy_from_slice(&guid);
        buf[960..964].copy_from_slice(&0x9000_0010u32.to_le_bytes());

        let parsed = parse_shell_tray_data(&buf).expect("parse Win11 26200 sample");
        assert_eq!(parsed.dw_message, NIM_MODIFY);
        assert_eq!(parsed.cb_size, 960);
        assert_eq!(parsed.owner_hwnd, 0x8001_0002u32 as i32 as i64);
        assert!(parsed.owner_hwnd < 0, "4-byte handle must be sign-extended");
        assert_eq!(parsed.uid, 42);
        assert_eq!(parsed.u_flags, flags);
        assert_eq!(parsed.u_callback_message, 0x8123);
        assert_eq!(parsed.raw_hicon, 0x8765_4321u32 as i32 as i64);
        assert!(parsed.raw_hicon < 0, "4-byte hIcon must be sign-extended");
        assert_eq!(parsed.tip, "微信 72°C");
        assert_eq!(parsed.dw_state, NIS_HIDDEN);
        assert_eq!(parsed.dw_state_mask, NIS_HIDDEN | NIS_SHAREDICON);
        assert_eq!(parsed.info, "收到一条新消息");
        assert_eq!(parsed.u_timeout_or_version, 4);
        assert_eq!(parsed.info_title, "系统通知");
        assert_eq!(parsed.dw_info_flags, 4);
        assert_eq!(parsed.guid, Some(guid));
        assert_eq!(parsed.raw_balloon_icon, 0x9000_0010u32 as i32 as i64);
    }

    #[test]
    fn parse_shell_tray_data_rejects_short_or_bad_magic_and_zero_guid() {
        assert!(parse_shell_tray_data(&[0u8; 39]).is_none());

        let mut bad_magic = vec![0u8; 960];
        bad_magic[0..4].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        assert!(parse_shell_tray_data(&bad_magic).is_none());

        // Minimal 40-byte NIM_DELETE must parse cleanly without OOB reads.
        let mut min_del = vec![0u8; 40];
        min_del[0..4].copy_from_slice(&SHELL_TRAY_MAGIC.to_le_bytes());
        min_del[4..8].copy_from_slice(&NIM_DELETE.to_le_bytes());
        min_del[12..16].copy_from_slice(&0x0010_0020u32.to_le_bytes());
        min_del[16..20].copy_from_slice(&7u32.to_le_bytes());
        let del = parse_shell_tray_data(&min_del).expect("minimal 40B delete");
        assert_eq!(del.dw_message, NIM_DELETE);
        assert_eq!(del.owner_hwnd, 0x0010_0020);
        assert_eq!(del.uid, 7);
        assert_eq!(del.guid, None);

        // NIF_GUID set with all-zero GUID bytes yields None.
        let mut zero_guid = vec![0u8; 960];
        zero_guid[0..4].copy_from_slice(&SHELL_TRAY_MAGIC.to_le_bytes());
        zero_guid[20..24].copy_from_slice(&NIF_GUID.to_le_bytes());
        let parsed = parse_shell_tray_data(&zero_guid).expect("zero guid");
        assert_eq!(parsed.guid, None);
    }

    #[test]
    fn ipc_frame_roundtrip_hello_notify_icon_and_detached() {
        let hello = TapFrame::Hello(TapHello {
            explorer_pid: 4321,
            tray_tid: 8765,
            tray_hwnd: 0x0000_0000_000A_0010,
            dll_abi_flags: ABI_FLAG_DUAL_BG_RGBA | ABI_FLAG_WATCHDOG_ACTIVE,
        });
        let raw_hello = encode_frame(1, &hello).expect("encode hello");
        assert_eq!(&raw_hello[0..4], b"RTAP");
        assert_eq!(raw_hello.len(), IPC_HEADER_LEN + HELLO_PAYLOAD_LEN);
        let (hdr, dec_hello) = decode_frame(&raw_hello).expect("decode hello");
        assert_eq!(hdr.seq, 1);
        assert_eq!(hdr.kind, FRAME_KIND_HELLO);
        assert_eq!(dec_hello, hello);

        let rgba = vec![10, 20, 30, 255, 40, 50, 60, 128, 0, 0, 0, 0, 255, 255, 255, 255];
        let notify = TapFrame::NotifyIcon(TapNotifyIcon {
            dw_message: NIM_ADD,
            uid: 9,
            owner_hwnd: -0x7FFF_0000,
            u_flags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_GUID | NIF_INFO,
            u_callback_message: 0x8001,
            dw_state: 0,
            dw_state_mask: NIS_HIDDEN,
            u_timeout_or_version: 4,
            dw_info_flags: 1,
            guid: Some([0xAB; 16]),
            icon_width: 2,
            icon_height: 2,
            tip: "Clash Verge".into(),
            info: "Connected".into(),
            info_title: "Proxy".into(),
            icon_rgba: Some(rgba),
        });
        let raw_notify = encode_frame(2, &notify).expect("encode notify");
        let (hdr2, dec_notify) = decode_frame(&raw_notify).expect("decode notify");
        assert_eq!(hdr2.seq, 2);
        assert_eq!(hdr2.kind, FRAME_KIND_NOTIFY_ICON);
        assert_eq!(dec_notify, notify);

        let detached = TapFrame::Detached(DetachReason::HostProcessExited);
        let raw_det = encode_frame(3, &detached).expect("encode detached");
        assert_eq!(raw_det.len(), IPC_HEADER_LEN + DETACHED_PAYLOAD_LEN);
        let (hdr3, dec_det) = decode_frame(&raw_det).expect("decode detached");
        assert_eq!(hdr3.seq, 3);
        assert_eq!(hdr3.kind, FRAME_KIND_DETACHED);
        assert_eq!(dec_det, detached);
    }

    #[test]
    fn ipc_decoder_rejects_corrupt_and_oversized_frames() {
        let mut hello = encode_frame(
            1,
            &TapFrame::Hello(TapHello {
                explorer_pid: 1,
                tray_tid: 2,
                tray_hwnd: 3,
                dll_abi_flags: 3,
            }),
        )
        .unwrap();

        // Trailing garbage rejected.
        let mut with_extra = hello.clone();
        with_extra.push(0xFF);
        assert_eq!(
            decode_frame(&with_extra),
            Err(ProtocolError::PayloadLengthMismatch)
        );

        // Bad magic rejected.
        let mut bad_magic = hello.clone();
        bad_magic[0] = b'X';
        assert_eq!(decode_frame(&bad_magic), Err(ProtocolError::InvalidMagic));

        // Oversized payload_len (> 256 KiB) rejected in header check.
        hello[8..12].copy_from_slice(&(MAX_IPC_PAYLOAD_LEN + 1).to_le_bytes());
        assert_eq!(decode_header(&hello), Err(ProtocolError::PayloadTooLarge));

        // Invalid icon RGBA length rejected on encode.
        let bad_icon = TapFrame::NotifyIcon(TapNotifyIcon {
            dw_message: NIM_ADD,
            uid: 1,
            owner_hwnd: 1,
            u_flags: NIF_ICON,
            u_callback_message: 0,
            dw_state: 0,
            dw_state_mask: 0,
            u_timeout_or_version: 0,
            dw_info_flags: 0,
            guid: None,
            icon_width: 4,
            icon_height: 4,
            tip: String::new(),
            info: String::new(),
            info_title: String::new(),
            icon_rgba: Some(vec![0u8; 12]),
        });
        assert_eq!(
            encode_frame(1, &bad_icon),
            Err(ProtocolError::InvalidIconDimensions)
        );

        // NIM_SETVERSION with uFlags == 0 must still parse uTimeoutOrVersion at +808.
        let mut set_ver = vec![0u8; 960];
        set_ver[0..4].copy_from_slice(&SHELL_TRAY_MAGIC.to_le_bytes());
        set_ver[4..8].copy_from_slice(&NIM_SETVERSION.to_le_bytes());
        set_ver[12..16].copy_from_slice(&0x0040_0050u32.to_le_bytes());
        set_ver[16..20].copy_from_slice(&3u32.to_le_bytes());
        set_ver[20..24].copy_from_slice(&0u32.to_le_bytes()); // uFlags == 0
        set_ver[808..812].copy_from_slice(&4u32.to_le_bytes());
        let parsed_ver = parse_shell_tray_data(&set_ver).expect("NIM_SETVERSION");
        assert_eq!(parsed_ver.dw_message, NIM_SETVERSION);
        assert_eq!(parsed_ver.u_flags, 0);
        assert_eq!(parsed_ver.u_timeout_or_version, 4);

        // NIF_INFO with empty szInfo parses as empty string (balloon withdrawal).
        let mut withdraw = vec![0u8; 960];
        withdraw[0..4].copy_from_slice(&SHELL_TRAY_MAGIC.to_le_bytes());
        withdraw[4..8].copy_from_slice(&NIM_MODIFY.to_le_bytes());
        withdraw[20..24].copy_from_slice(&NIF_INFO.to_le_bytes());
        let parsed_wd = parse_shell_tray_data(&withdraw).expect("NIF_INFO withdraw");
        assert_eq!(parsed_wd.u_flags, NIF_INFO);
        assert!(parsed_wd.info.is_empty());

        // Decoder rejects non-zero reserved, bad boolean flag, and invalid detach reason.
        let mut notify_wire = encode_frame(
            5,
            &TapFrame::NotifyIcon(TapNotifyIcon {
                dw_message: NIM_DELETE,
                uid: 1,
                owner_hwnd: 1,
                u_flags: 0,
                u_callback_message: 0,
                dw_state: 0,
                dw_state_mask: 0,
                u_timeout_or_version: 0,
                dw_info_flags: 0,
                guid: None,
                icon_width: 0,
                icon_height: 0,
                tip: String::new(),
                info: String::new(),
                info_title: String::new(),
                icon_rgba: None,
            }),
        )
        .unwrap();
        notify_wire[IPC_HEADER_LEN + 42] = 1; // reserved != 0
        assert_eq!(
            decode_frame(&notify_wire),
            Err(ProtocolError::NonZeroReserved)
        );
        notify_wire[IPC_HEADER_LEN + 42] = 0;
        notify_wire[IPC_HEADER_LEN + 40] = 2; // has_guid > 1
        assert_eq!(
            decode_frame(&notify_wire),
            Err(ProtocolError::InvalidBooleanFlag)
        );

        let mut bad_det = encode_frame(6, &TapFrame::Detached(DetachReason::PipeError)).unwrap();
        bad_det[IPC_HEADER_LEN..IPC_HEADER_LEN + 4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            decode_frame(&bad_det),
            Err(ProtocolError::InvalidDetachReason)
        );
    }
}
