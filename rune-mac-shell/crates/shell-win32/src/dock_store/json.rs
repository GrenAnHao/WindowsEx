use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::core::HSTRING;

use crate::{Result, ShellWin32Error};

const HRESULT_ACCESS_DENIED: i32 = 0x8007_0005_u32 as i32;
const HRESULT_SHARING_VIOLATION: i32 = 0x8007_0020_u32 as i32;

/// Atomically writes `bytes` to `path` via a unique sibling staging file and
/// `MoveFileExW` (`MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`), retrying
/// briefly when Windows AV/indexers hold a transient sharing or access lock on `path`.
pub fn atomic_write_bytes_file(path: &Path, bytes: &[u8], fallback_name: &str) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            ShellWin32Error::InvalidState(format!(
                "create store dir {}: {e}",
                parent.display()
            ))
        })?;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(fallback_name);
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_name = format!("{file_name}.tmp.{}.{seq}", std::process::id());
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };

    if let Err(e) = std::fs::write(&tmp_path, bytes) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ShellWin32Error::InvalidState(format!(
            "write temp {}: {e}",
            tmp_path.display()
        )));
    }

    let wide_src = HSTRING::from(tmp_path.as_os_str());
    let wide_dst = HSTRING::from(path.as_os_str());
    const RETRY_DELAYS_MS: [u64; 4] = [15, 30, 60, 120];
    let mut attempt = 0usize;
    loop {
        match unsafe {
            MoveFileExW(
                &wide_src,
                &wide_dst,
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } {
            Ok(()) => return Ok(()),
            Err(e) => {
                let code = e.code().0;
                let transient =
                    code == HRESULT_SHARING_VIOLATION || code == HRESULT_ACCESS_DENIED;
                if transient && attempt < RETRY_DELAYS_MS.len() {
                    std::thread::sleep(Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                    attempt += 1;
                    continue;
                }
                let _ = std::fs::remove_file(&tmp_path);
                return Err(ShellWin32Error::win32("MoveFileExW(atomic_write_bytes_file)", e));
            }
        }
    }
}

/// Atomically writes UTF-8 `text` to `path` via a unique sibling staging file and `MoveFileExW`.
pub fn atomic_write_text_file(path: &Path, text: &str, fallback_name: &str) -> Result<()> {
    atomic_write_bytes_file(path, text.as_bytes(), fallback_name)
}

pub(crate) fn atomic_write_json_file(path: &Path, json: &str, fallback_name: &str) -> Result<()> {
    atomic_write_text_file(path, json, fallback_name)
}

pub(crate) fn json_escape_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub(super) struct JsonCursor<'a> {
    bytes: &'a [u8],
    pub(super) pos: usize,
}

impl<'a> JsonCursor<'a> {
    pub(super) fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    pub(super) fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    pub(super) fn expect_byte(&mut self, expected: u8) -> Result<()> {
        self.skip_ws();
        match self.bytes.get(self.pos).copied() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            other => Err(ShellWin32Error::InvalidState(format!(
                "JSON syntax error at byte {}: expected '{}', got {:?}",
                self.pos, expected as char, other
            ))),
        }
    }

    pub(super) fn parse_string(&mut self) -> Result<String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                return Ok(out);
            }
            if b == b'\\' {
                if self.pos >= self.bytes.len() {
                    return Err(ShellWin32Error::InvalidState(
                        "unexpected EOF in JSON string escape".into(),
                    ));
                }
                let esc = self.bytes[self.pos];
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{08}'),
                    b'f' => out.push('\u{0C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            // UTF-16 surrogate pair
                            if self.pos + 2 <= self.bytes.len()
                                && self.bytes[self.pos] == b'\\'
                                && self.bytes[self.pos + 1] == b'u'
                            {
                                self.pos += 2;
                                let low = self.parse_hex4()?;
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let combined = 0x10000
                                        + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                    if let Some(ch) = char::from_u32(combined) {
                                        out.push(ch);
                                        continue;
                                    }
                                }
                            }
                            return Err(ShellWin32Error::InvalidState(
                                "invalid UTF-16 surrogate in JSON".into(),
                            ));
                        }
                        if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        }
                    }
                    other => {
                        return Err(ShellWin32Error::InvalidState(format!(
                            "unsupported JSON escape '\\{}'",
                            other as char
                        )));
                    }
                }
            } else {
                // Copy UTF-8 character cleanly from original str slice.
                let start = self.pos - 1;
                let rest = std::str::from_utf8(&self.bytes[start..]).map_err(|_| {
                    ShellWin32Error::InvalidState("invalid UTF-8 in JSON string".into())
                })?;
                let ch = rest.chars().next().ok_or_else(|| {
                    ShellWin32Error::InvalidState("unexpected EOF in JSON string".into())
                })?;
                out.push(ch);
                self.pos = start + ch.len_utf8();
            }
        }
        Err(ShellWin32Error::InvalidState(
            "unterminated JSON string".into(),
        ))
    }

    fn parse_hex4(&mut self) -> Result<u16> {
        if self.pos + 4 > self.bytes.len() {
            return Err(ShellWin32Error::InvalidState(
                "truncated \\uXXXX escape in JSON".into(),
            ));
        }
        let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
            .map_err(|_| ShellWin32Error::InvalidState("invalid hex in \\uXXXX".into()))?;
        self.pos += 4;
        u16::from_str_radix(hex, 16)
            .map_err(|_| ShellWin32Error::InvalidState(format!("invalid hex '{hex}'")))
    }

    pub(super) fn parse_optional_string(&mut self) -> Result<Option<String>> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"null") {
            self.pos += 4;
            Ok(None)
        } else {
            self.parse_string().map(Some)
        }
    }

    pub(super) fn parse_u32(&mut self) -> Result<u32> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == start {
            return Err(ShellWin32Error::InvalidState(format!(
                "expected unsigned integer at byte {}",
                self.pos
            )));
        }
        let digits = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| ShellWin32Error::InvalidState("invalid integer bytes".into()))?;
        digits
            .parse::<u32>()
            .map_err(|e| ShellWin32Error::InvalidState(format!("invalid u32 '{digits}': {e}")))
    }

    pub(super) fn parse_bool(&mut self) -> Result<bool> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"true") {
            self.pos += 4;
            Ok(true)
        } else if self.bytes[self.pos..].starts_with(b"false") {
            self.pos += 5;
            Ok(false)
        } else {
            Err(ShellWin32Error::InvalidState(format!(
                "expected boolean at byte {}",
                self.pos
            )))
        }
    }

    pub(super) fn skip_unknown_value(&mut self) -> Result<()> {
        match self.peek() {
            Some(b'"') => {
                let _ = self.parse_string()?;
                Ok(())
            }
            Some(b'{') => {
                self.pos += 1;
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    let _ = self.parse_string()?;
                    self.expect_byte(b':')?;
                    self.skip_unknown_value()?;
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => {
                            return Err(ShellWin32Error::InvalidState(
                                "malformed JSON object".into(),
                            ));
                        }
                    }
                }
            }
            Some(b'[') => {
                self.pos += 1;
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_unknown_value()?;
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => {
                            return Err(ShellWin32Error::InvalidState(
                                "malformed JSON array".into(),
                            ));
                        }
                    }
                }
            }
            Some(_) => {
                while self.pos < self.bytes.len()
                    && !matches!(self.bytes[self.pos], b',' | b'}' | b']')
                    && !self.bytes[self.pos].is_ascii_whitespace()
                {
                    self.pos += 1;
                }
                Ok(())
            }
            None => Err(ShellWin32Error::InvalidState("unexpected EOF in JSON".into())),
        }
    }
}
