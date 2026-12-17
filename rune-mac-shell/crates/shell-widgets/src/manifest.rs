use std::collections::HashSet;

use shell_widget_ir::{SfSymbol, WidgetCategory, WidgetManifest, WidgetSize};

use crate::host::HostLogBuffer;

pub const ALLOWED_PERMISSIONS: &[&str] = &[
    "time", "sys.metrics", "audio.control", "media.control", "clipboard.summary",
    "net.http", "storage.kv", "compute", "deep_link", "photos.folder",
];

pub fn is_valid_allow_domain(raw: &str) -> bool {
    let d = raw.trim();
    if d.is_empty() || d.len() > 253 || d.contains(['*', '/', ':', '@'])
        || d.eq_ignore_ascii_case("localhost") || d.ends_with(".localhost") || d.ends_with(".local")
        || d.starts_with('.') || d.ends_with('.') || !d.contains('.') || d.parse::<std::net::IpAddr>().is_ok()
    {
        return false;
    }
    d.split('.').all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

#[inline]
pub fn is_clipboard_preview_permitted(manifest: &WidgetManifest) -> bool {
    has_permission(manifest, "clipboard.summary") && !has_permission(manifest, "net.http")
}

#[inline]
pub fn has_permission(manifest: &WidgetManifest, perm: &str) -> bool {
    manifest.permissions.iter().any(|p| p == perm)
}

pub fn decode_manifest_value(val: rune_script::Value, fallback_id: &str, log_buf: Option<&HostLogBuffer>) -> Result<WidgetManifest, String> {
    let obj: rune_script::runtime::Object = rune_script::from_value(val).map_err(|_| "manifest() must return an Object map `#{ ... }`".to_string())?;
    let rs = |k: &str| obj.get(k).and_then(|v| rune_script::from_value::<String>(v.clone()).ok());
    let strs = |k: &str, err: &str| -> Result<Vec<String>, String> {
        let Some(v) = obj.get(k) else { return Ok(Vec::new()); };
        rune_script::from_value::<Vec<String>>(v.clone()).map_err(|_| err.into())
    };
    let id = rs("id").unwrap_or_else(|| fallback_id.into());
    let mut supported_sizes: Vec<_> = strs("sizes", "manifest.sizes must be an array of size strings")?.into_iter()
        .map(|r| WidgetSize::from_str_id(&r).ok_or_else(|| format!("unknown widget size `{r}` in manifest.sizes")))
        .collect::<Result<Vec<_>, _>>()?;
    let mut seen = HashSet::new();
    supported_sizes.retain(|s| seen.insert(*s));
    if supported_sizes.is_empty() { supported_sizes.extend([WidgetSize::Small, WidgetSize::Medium]); }

    let mut permissions = Vec::new();
    for raw in strs("permissions", "manifest.permissions must be an array of strings")? {
        let perm = raw.trim().to_string();
        if !ALLOWED_PERMISSIONS.contains(&perm.as_str()) { return Err(format!("disallowed permission `{perm}` in manifest")); }
        if !permissions.contains(&perm) { permissions.push(perm); }
    }
    let mut allow_domains = Vec::new();
    for raw in strs("allow_domains", "manifest.allow_domains must be an array of domain strings")? {
        let norm = raw.trim().to_ascii_lowercase();
        if !is_valid_allow_domain(&norm) { return Err(format!("invalid allow_domains entry `{raw}`: only strict HTTPS hostnames are permitted")); }
        if !allow_domains.contains(&norm) { allow_domains.push(norm); }
    }
    let manifest = WidgetManifest {
        name: rs("name").unwrap_or_else(|| id.clone()), description: rs("description").unwrap_or_default(),
        author: rs("author").unwrap_or_else(|| "rune-mac-shell".into()),
        category: rs("category").map(|s| WidgetCategory::from_str_name(&s)).unwrap_or(WidgetCategory::Utilities),
        icon: rs("icon").and_then(|s| SfSymbol::from_name(&s)).unwrap_or(SfSymbol::Sparkles),
        accent_rgb: obj.get("accent_rgb").and_then(|v| rune_script::from_value::<Vec<i64>>(v.clone()).ok())
            .filter(|v| v.len() == 3).map_or([0, 122, 255], |v| [v[0].clamp(0, 255) as u8, v[1].clamp(0, 255) as u8, v[2].clamp(0, 255) as u8]),
        default_refresh_secs: obj.get("default_refresh_secs").and_then(|v| rune_script::from_value::<i64>(v.clone()).ok())
            .filter(|n| *n >= 0).map_or(60, |n| (n as u64).clamp(1, 86_400)),
        id, supported_sizes, permissions, allow_domains,
    };
    if !is_clipboard_preview_permitted(&manifest) && has_permission(&manifest, "clipboard.summary") && let Some(logs) = log_buf {
        logs.push_warn("manifest", format!("widget `{}` declares both `clipboard.summary` and `net.http`: clipboard preview redacted", manifest.id));
    }
    Ok(manifest)
}
