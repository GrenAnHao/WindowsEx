use std::collections::HashSet;

use shell_widget_ir::{SfSymbol, WidgetCategory, WidgetManifest, WidgetSize};

use crate::host::HostLogBuffer;

/// Strictly allowlisted host capability permissions a widget manifest may request.
pub const ALLOWED_PERMISSIONS: &[&str] = &[
    "time",
    "sys.metrics",
    "audio.control",
    "media.control",
    "clipboard.summary",
    "net.http",
    "storage.kv",
    "compute",
    "deep_link",
    "photos.folder",
];

/// Validates `allow_domains` entry: strict lowercase HTTPS hostname, no scheme, no path, no
/// wildcards, no localhost, no raw IPv4/IPv6 literals.
pub fn is_valid_allow_domain(raw: &str) -> bool {
    let domain = raw.trim();
    if domain.is_empty()
        || domain.len() > 253
        || domain.contains('*')
        || domain.contains('/')
        || domain.contains(':')
        || domain.contains('@')
        || domain.eq_ignore_ascii_case("localhost")
        || domain.ends_with(".localhost")
        || domain.ends_with(".local")
        || domain.starts_with('.')
        || domain.ends_with('.')
        || !domain.contains('.')
    {
        return false;
    }
    if domain.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    domain.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

/// Hard privacy interlock: `clipboard.summary` preview text is suppressed whenever `net.http`
/// is also declared on the same widget manifest.
#[inline]
pub fn is_clipboard_preview_permitted(manifest: &WidgetManifest) -> bool {
    let has_clip = manifest.permissions.iter().any(|p| p == "clipboard.summary");
    let has_net = manifest.permissions.iter().any(|p| p == "net.http");
    has_clip && !has_net
}

/// Checks whether a manifest explicitly requests a specific permission string.
#[inline]
pub fn has_permission(manifest: &WidgetManifest, perm: &str) -> bool {
    manifest.permissions.iter().any(|p| p == perm)
}

/// Decodes and validates the `pub fn manifest()` Rune object against security policies.
pub fn decode_manifest_value(
    val: rune_script::Value,
    fallback_id: &str,
    log_buf: Option<&HostLogBuffer>,
) -> Result<WidgetManifest, String> {
    let obj: rune_script::runtime::Object = rune_script::from_value(val)
        .map_err(|_| "manifest() must return an Object map `#{ ... }`".to_string())?;
    let id = read_str(&obj, "id").unwrap_or_else(|| fallback_id.to_string());
    let name = read_str(&obj, "name").unwrap_or_else(|| id.clone());
    let description = read_str(&obj, "description").unwrap_or_default();
    let author = read_str(&obj, "author").unwrap_or_else(|| "rune-mac-shell".to_string());
    let category = read_str(&obj, "category")
        .map(|s| WidgetCategory::from_str_name(&s))
        .unwrap_or(WidgetCategory::Utilities);
    let icon = read_str(&obj, "icon")
        .and_then(|s| SfSymbol::from_name(&s))
        .unwrap_or(SfSymbol::Sparkles);
    let accent_rgb = read_rgb(&obj, "accent_rgb").unwrap_or([0, 122, 255]);
    let default_refresh_secs = read_u64(&obj, "default_refresh_secs")
        .unwrap_or(60)
        .clamp(1, 86_400);

    let mut supported_sizes = read_sizes(&obj)?;
    if supported_sizes.is_empty() {
        supported_sizes.push(WidgetSize::Small);
        supported_sizes.push(WidgetSize::Medium);
    }

    let permissions = read_and_validate_permissions(&obj)?;
    let allow_domains = read_and_validate_domains(&obj)?;

    let manifest = WidgetManifest {
        id,
        name,
        description,
        author,
        category,
        accent_rgb,
        icon,
        supported_sizes,
        permissions,
        allow_domains,
        default_refresh_secs,
    };

    if has_permission(&manifest, "clipboard.summary") && has_permission(&manifest, "net.http")
        && let Some(logs) = log_buf
    {
        logs.push_warn(
            "manifest",
            format!(
                "widget `{}` declares both `clipboard.summary` and `net.http`: clipboard preview redacted",
                manifest.id
            ),
        );
    }
    Ok(manifest)
}

fn read_str(obj: &rune_script::runtime::Object, key: &str) -> Option<String> {
    let v = obj.get(key)?;
    rune_script::from_value::<String>(v.clone()).ok()
}

fn read_u64(obj: &rune_script::runtime::Object, key: &str) -> Option<u64> {
    let v = obj.get(key)?;
    rune_script::from_value::<i64>(v.clone())
        .ok()
        .filter(|n| *n >= 0)
        .map(|n| n as u64)
}

fn read_rgb(obj: &rune_script::runtime::Object, key: &str) -> Option<[u8; 3]> {
    let v = obj.get(key)?;
    let vec = rune_script::from_value::<Vec<i64>>(v.clone()).ok()?;
    if vec.len() != 3 {
        return None;
    }
    Some([
        vec[0].clamp(0, 255) as u8,
        vec[1].clamp(0, 255) as u8,
        vec[2].clamp(0, 255) as u8,
    ])
}

fn read_sizes(obj: &rune_script::runtime::Object) -> Result<Vec<WidgetSize>, String> {
    let Some(v) = obj.get("sizes") else {
        return Ok(Vec::new());
    };
    let list = rune_script::from_value::<Vec<String>>(v.clone())
        .map_err(|_| "manifest.sizes must be an array of size strings".to_string())?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in list {
        let size = WidgetSize::from_str_id(&raw)
            .ok_or_else(|| format!("unknown widget size `{raw}` in manifest.sizes"))?;
        if seen.insert(size) {
            out.push(size);
        }
    }
    Ok(out)
}

fn read_and_validate_permissions(
    obj: &rune_script::runtime::Object,
) -> Result<Vec<String>, String> {
    let Some(v) = obj.get("permissions") else {
        return Ok(Vec::new());
    };
    let list = rune_script::from_value::<Vec<String>>(v.clone())
        .map_err(|_| "manifest.permissions must be an array of strings".to_string())?;
    let mut out = Vec::new();
    for raw in list {
        let perm = raw.trim().to_string();
        if !ALLOWED_PERMISSIONS.contains(&perm.as_str()) {
            return Err(format!("disallowed permission `{perm}` in manifest"));
        }
        if !out.contains(&perm) {
            out.push(perm);
        }
    }
    Ok(out)
}

fn read_and_validate_domains(obj: &rune_script::runtime::Object) -> Result<Vec<String>, String> {
    let Some(v) = obj.get("allow_domains") else {
        return Ok(Vec::new());
    };
    let list = rune_script::from_value::<Vec<String>>(v.clone())
        .map_err(|_| "manifest.allow_domains must be an array of domain strings".to_string())?;
    let mut out = Vec::new();
    for raw in list {
        let norm = raw.trim().to_ascii_lowercase();
        if !is_valid_allow_domain(&norm) {
            return Err(format!(
                "invalid allow_domains entry `{raw}`: only strict HTTPS hostnames are permitted"
            ));
        }
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    Ok(out)
}
