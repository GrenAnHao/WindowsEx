use rune_script::runtime::{Object, VmError, VmResult};
use rune_script::{ContextError, Module};

use crate::host::context::{obj_with_ctx, read_bits, rune_obj};
use crate::manifest::is_clipboard_preview_permitted;

const MAX_CLIPBOARD_PREVIEW_CHARS: usize = 120;

/// Redacts credentials, tokens, keys, and long numeric sequences before clamping to 120 chars.
pub fn sanitize_clipboard_summary(raw: &str) -> String {
    let mut cleaned = String::new();
    for word in raw.split_whitespace() {
        if !cleaned.is_empty() { cleaned.push(' '); }
        cleaned.push_str(if looks_like_secret_token(word) { "[REDACTED]" } else { word });
    }
    if cleaned.chars().count() <= MAX_CLIPBOARD_PREVIEW_CHARS { return cleaned; }
    let mut out: String = cleaned.chars().take(MAX_CLIPBOARD_PREVIEW_CHARS - 3).collect();
    out.push_str("...");
    out
}

fn looks_like_secret_token(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    if (word.starts_with("eyJ") && word.contains('.') && word.len() >= 24)
        || lower.starts_with("sk-") || lower.starts_with("ghp_") || lower.starts_with("gho_")
        || lower.starts_with("github_pat_") || word.starts_with("AIza") || word.starts_with("AKIA")
        || ["bearer", "password=", "secret=", "token="].iter().any(|p| lower.contains(p))
    {
        return true;
    }
    let digits = word.bytes().filter(u8::is_ascii_digit).count();
    word.bytes().all(|b| b.is_ascii_digit() || b == b'-' || b == b' ') && (13..=19).contains(&digits)
}

/// Installs `::host::clipboard::summary()` with manifest permission + `net.http` interlock.
pub fn install_clipboard_module(ctx: &mut rune_script::Context) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["clipboard"])?;
    m.function("summary", || -> VmResult<Object> {
        obj_with_ctx(|h| {
            h.mark_read(read_bits::CLIPBOARD);
            h.require_permission("clipboard.summary").map_err(VmError::panic)?;
            let ok = is_clipboard_preview_permitted(&h.manifest);
            let preview = if ok { sanitize_clipboard_summary(&h.telemetry.clipboard_preview) } else { String::new() };
            rune_obj!(
                "preview" => preview.as_str(),
                "mime" => h.telemetry.clipboard_mime.as_str(),
                "char_count" => h.telemetry.clipboard_char_count as i64,
                "redacted_by_net_policy" => !ok,
                "seq" => h.telemetry.clipboard_seq as i64,
            )
        })
    }).build()?;
    ctx.install(m)
}
