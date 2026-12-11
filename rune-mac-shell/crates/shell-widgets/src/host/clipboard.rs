use rune_script::runtime::{Object, VmError, VmResult};
use rune_script::{ContextError, Module, ToValue};

use crate::host::context::{HostExecSlot, current_exec_ctx};
use crate::manifest::is_clipboard_preview_permitted;

const MAX_CLIPBOARD_PREVIEW_CHARS: usize = 120;

/// Redacts credentials, tokens, keys, and long numeric sequences before clamping to 120 chars.
pub fn sanitize_clipboard_summary(raw: &str) -> String {
    let single_line: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut tokens = Vec::new();
    for word in single_line.split(' ') {
        if word.is_empty() {
            continue;
        }
        if looks_like_secret_token(word) {
            tokens.push("[REDACTED]");
        } else {
            tokens.push(word);
        }
    }
    let cleaned = tokens.join(" ");
    let mut out = String::new();
    for (idx, ch) in cleaned.chars().enumerate() {
        if idx >= MAX_CLIPBOARD_PREVIEW_CHARS.saturating_sub(3) && cleaned.chars().count() > MAX_CLIPBOARD_PREVIEW_CHARS {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
}

fn looks_like_secret_token(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    if word.starts_with("eyJ") && word.contains('.') && word.len() >= 24 {
        return true;
    }
    if lower.starts_with("sk-")
        || lower.starts_with("ghp_")
        || lower.starts_with("gho_")
        || lower.starts_with("github_pat_")
        || word.starts_with("AIza")
        || word.starts_with("AKIA")
        || lower.contains("bearer")
        || lower.contains("password=")
        || lower.contains("secret=")
        || lower.contains("token=")
    {
        return true;
    }
    let digit_only: String = word.chars().filter(|c| c.is_ascii_digit()).collect();
    let only_digits_and_sep = word.chars().all(|c| c.is_ascii_digit() || c == '-' || c == ' ');
    only_digits_and_sep && (13..=19).contains(&digit_only.len())
}

/// Installs `::host::clipboard::summary()` with manifest permission + `net.http` interlock.
pub fn install_clipboard_module(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["clipboard"])?;
    m.function("summary", move || -> VmResult<Object> {
        let Some(host) = current_exec_ctx(&exec_slot) else {
            return VmResult::Ok(Object::new());
        };
        if let Err(err) = host.require_permission("clipboard.summary") {
            return VmResult::Err(VmError::panic(err));
        }
        let preview_ok = is_clipboard_preview_permitted(&host.manifest);
        let preview = if preview_ok {
            sanitize_clipboard_summary(&host.telemetry.clipboard_preview)
        } else {
            String::new()
        };
        let mut obj = Object::new();
        let _ = obj.insert("preview".try_into().unwrap(), preview.as_str().to_value().unwrap());
        let _ = obj.insert(
            "mime".try_into().unwrap(),
            host.telemetry.clipboard_mime.as_str().to_value().unwrap(),
        );
        let _ = obj.insert(
            "char_count".try_into().unwrap(),
            (host.telemetry.clipboard_char_count as i64).to_value().unwrap(),
        );
        let _ = obj.insert(
            "redacted_by_net_policy".try_into().unwrap(),
            (!preview_ok).to_value().unwrap(),
        );
        let _ = obj.insert(
            "seq".try_into().unwrap(),
            (host.telemetry.clipboard_seq as i64).to_value().unwrap(),
        );
        VmResult::Ok(obj)
    })
    .build()?;
    ctx.install(m)
}
