use std::path::PathBuf;

use crate::dock_store::json_escape_str;
use crate::{Result, ShellWin32Error};

use super::super::types::TRAY_LAYOUT_SCHEMA_VERSION;
use super::keys::TrayLayoutConfig;

/// Returns the default `%APPDATA%\rune-mac-shell\tray_layout.json` storage path.
pub fn default_tray_layout_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("rune-mac-shell")
            .join("tray_layout.json"),
    )
}

/// Serializes [`TrayLayoutConfig`] into formatted UTF-8 JSON.
pub fn encode_tray_layout_json(config: &TrayLayoutConfig) -> String {
    let norm = config.clone().normalized();
    let mut out = format!(
        "{{\n  \"schema_version\": {},\n  \"is_expanded\": {},\n  \"pinned_keys\": [",
        norm.schema_version.max(TRAY_LAYOUT_SCHEMA_VERSION),
        if norm.is_expanded { "true" } else { "false" }
    );
    if !norm.pinned_keys.is_empty() {
        out.push('\n');
        for (idx, key) in norm.pinned_keys.iter().enumerate() {
            out.push_str("    ");
            json_escape_str(key, &mut out);
            if idx + 1 < norm.pinned_keys.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  ");
    }
    out.push_str("],\n  \"collapsible_keys\": [");
    if !norm.collapsible_keys.is_empty() {
        out.push('\n');
        for (idx, key) in norm.collapsible_keys.iter().enumerate() {
            out.push_str("    ");
            json_escape_str(key, &mut out);
            if idx + 1 < norm.collapsible_keys.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  ");
    }
    out.push_str("]\n}\n");
    out
}

struct TrayJsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> TrayJsonCursor<'a> {
    fn new(input: &'a str) -> Self {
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

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<()> {
        self.skip_ws();
        match self.bytes.get(self.pos).copied() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            other => Err(ShellWin32Error::InvalidState(format!(
                "tray_layout JSON syntax error at byte {}: expected '{}', got {:?}",
                self.pos, expected as char, other
            ))),
        }
    }

    fn parse_hex4(&mut self) -> Result<u16> {
        if self.pos + 4 > self.bytes.len() {
            return Err(ShellWin32Error::InvalidState(
                "unexpected EOF in JSON \\uXXXX escape".into(),
            ));
        }
        let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
            .map_err(|_| ShellWin32Error::InvalidState("invalid UTF-8 in \\uXXXX escape".into()))?;
        let val = u16::from_str_radix(hex, 16)
            .map_err(|_| ShellWin32Error::InvalidState(format!("invalid hex escape '\\u{hex}'")))?;
        self.pos += 4;
        Ok(val)
    }

    fn parse_string(&mut self) -> Result<String> {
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
                                "invalid UTF-16 surrogate pair in tray_layout JSON".into(),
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
                let start = self.pos - 1;
                let rest = std::str::from_utf8(&self.bytes[start..]).map_err(|_| {
                    ShellWin32Error::InvalidState("invalid UTF-8 in tray_layout JSON string".into())
                })?;
                let ch = rest.chars().next().ok_or_else(|| {
                    ShellWin32Error::InvalidState("unexpected EOF in tray_layout JSON string".into())
                })?;
                out.push(ch);
                self.pos = start + ch.len_utf8();
            }
        }
        Err(ShellWin32Error::InvalidState(
            "unterminated string in tray_layout JSON".into(),
        ))
    }

    fn parse_bool(&mut self) -> Result<bool> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"true") {
            self.pos += 4;
            Ok(true)
        } else if self.bytes[self.pos..].starts_with(b"false") {
            self.pos += 5;
            Ok(false)
        } else {
            Err(ShellWin32Error::InvalidState(format!(
                "expected JSON boolean at byte {}",
                self.pos
            )))
        }
    }

    fn parse_u32(&mut self) -> Result<u32> {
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
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| ShellWin32Error::InvalidState("invalid UTF-8 integer".into()))?;
        s.parse::<u32>()
            .map_err(|e| ShellWin32Error::InvalidState(format!("invalid u32 '{s}': {e}")))
    }

    fn parse_string_array(&mut self) -> Result<Vec<String>> {
        self.expect_byte(b'[')?;
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(items);
        }
        loop {
            items.push(self.parse_string()?);
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(items);
                }
                other => {
                    return Err(ShellWin32Error::InvalidState(format!(
                        "expected ',' or ']' in string array at byte {}, got {:?}",
                        self.pos, other
                    )));
                }
            }
        }
    }

    fn skip_value(&mut self, depth: usize) -> Result<()> {
        if depth > 32 {
            return Err(ShellWin32Error::InvalidState(
                "JSON nesting depth exceeded".into(),
            ));
        }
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
                    self.skip_value(depth + 1)?;
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        other => {
                            return Err(ShellWin32Error::InvalidState(format!(
                                "invalid object separator at byte {}: {:?}",
                                self.pos, other
                            )));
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
                    self.skip_value(depth + 1)?;
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        other => {
                            return Err(ShellWin32Error::InvalidState(format!(
                                "invalid array separator at byte {}: {:?}",
                                self.pos, other
                            )));
                        }
                    }
                }
            }
            Some(b't') if self.bytes[self.pos..].starts_with(b"true") => {
                self.pos += 4;
                Ok(())
            }
            Some(b'f') if self.bytes[self.pos..].starts_with(b"false") => {
                self.pos += 5;
                Ok(())
            }
            Some(b'n') if self.bytes[self.pos..].starts_with(b"null") => {
                self.pos += 4;
                Ok(())
            }
            Some(b'-' | b'0'..=b'9') => {
                if self.bytes[self.pos] == b'-' {
                    self.pos += 1;
                }
                let digit_start = self.pos;
                while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
                if self.pos == digit_start {
                    return Err(ShellWin32Error::InvalidState("invalid JSON number".into()));
                }
                if self.bytes.get(self.pos) == Some(&b'.') {
                    self.pos += 1;
                    while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                        self.pos += 1;
                    }
                }
                if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
                    self.pos += 1;
                    if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                        self.pos += 1;
                    }
                    while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                        self.pos += 1;
                    }
                }
                Ok(())
            }
            other => Err(ShellWin32Error::InvalidState(format!(
                "unexpected JSON token at byte {}: {:?}",
                self.pos, other
            ))),
        }
    }
}

/// Parses [`TrayLayoutConfig`] from UTF-8 JSON produced by [`encode_tray_layout_json`].
pub fn decode_tray_layout_json(input: &str) -> Result<TrayLayoutConfig> {
    let mut cur = TrayJsonCursor::new(input);
    cur.expect_byte(b'{')?;
    let mut out = TrayLayoutConfig::default();
    if cur.peek() == Some(b'}') {
        cur.pos += 1;
        if cur.peek().is_some() {
            return Err(ShellWin32Error::InvalidState(
                "unexpected trailing tokens after tray_layout JSON object".into(),
            ));
        }
        return Ok(out.normalized());
    }

    loop {
        let key = cur.parse_string()?;
        cur.expect_byte(b':')?;
        match key.as_str() {
            "schema_version" => out.schema_version = cur.parse_u32()?,
            "is_expanded" => out.is_expanded = cur.parse_bool()?,
            "pinned_keys" => out.pinned_keys = cur.parse_string_array()?,
            "collapsible_keys" => out.collapsible_keys = cur.parse_string_array()?,
            _ => cur.skip_value(0)?,
        }
        match cur.peek() {
            Some(b',') => cur.pos += 1,
            Some(b'}') => {
                cur.pos += 1;
                break;
            }
            other => {
                return Err(ShellWin32Error::InvalidState(format!(
                    "expected ',' or '}}' in tray_layout JSON at byte {}, got {:?}",
                    cur.pos, other
                )));
            }
        }
    }

    if cur.peek().is_some() {
        return Err(ShellWin32Error::InvalidState(
            "unexpected trailing tokens after tray_layout JSON object".into(),
        ));
    }
    Ok(out.normalized())
}
