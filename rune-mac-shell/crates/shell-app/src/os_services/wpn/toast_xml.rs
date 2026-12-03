#![forbid(unsafe_code)]
//! Unified Windows Toast XML parser merging `ToastGeneric`, `ToastText02`, and
//! `ToastImageAndText02` support (Task 2.5).
//!
//! Zero external XML crate dependencies. Handles:
//! - `<toast launch="..." activationType="..." scenario="...">`
//! - `<header id="..." title="..."/>`
//! - `<binding template="...">`
//! - `<text ...>...</text>` (including self-closing `<text/>`, `placement="attribution"`,
//!   nested tag stripping, and full named + decimal/hex XML entity decoding)
//! - `<image ... src="..."/>` (preferring `placement="appLogoOverride"`, falling back to the
//!   first non-`hero` `<image>` such as `ToastImageAndText02`'s `<image id="1" src="..."/>`).

use shell_win32::ToastXmlMetadata;

/// Structured fields parsed from a Windows Toast XML `<toast>` payload.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ParsedToast {
    /// `<binding template="...">` attribute if present (e.g. `ToastGeneric`, `ToastText02`,
    /// `ToastImageAndText02`).
    pub template: String,
    /// Primary heading (`<text>` #1 excluding attribution).
    pub title: String,
    /// Body text (`<text>` #2.. joined with `" · "`).
    pub body: String,
    /// Attribution line (`<text placement="attribution">`), e.g. `"通过 Microsoft Edge"`.
    pub attribution: String,
    /// `<toast launch="...">` payload.
    pub launch: String,
    /// `<toast activationType="...">` (defaults to `"foreground"` when omitted).
    pub activation_type: String,
    /// `<toast scenario="...">` (`"alarm"`, `"reminder"`, `"incomingCall"`, `"urgent"`, etc.).
    pub scenario: String,
    /// Resolved raw `src` URI from `<image placement="appLogoOverride">` or non-hero fallback.
    pub app_logo: Option<String>,
    /// `<header title="...">` group title if present.
    pub header_group: String,
}

impl ParsedToast {
    /// Converts this parsed toast into `shell_win32::ToastXmlMetadata` for Action Center detail
    /// compatibility.
    pub fn to_badges_metadata(&self) -> ToastXmlMetadata {
        ToastXmlMetadata {
            title: self.title.clone(),
            body: self.body.clone(),
            attribution: self.attribution.clone(),
            launch_arg: self.launch.clone(),
            activation_type: self.activation_type.clone(),
            logo_override_path: self.app_logo.clone(),
        }
    }
}

/// Decodes standard XML named entities (`&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`) and numeric
/// character references (`&#123;`, `&#x1F514;`) in a single pass (never double-unescapes `&amp;lt;`).
pub fn unescape_xml_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp + 1..];
        if let Some(semi) = rest.find(';') {
            let entity = &rest[..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &rest[semi + 1..];
            } else {
                out.push('&');
            }
        } else {
            out.push('&');
            break;
        }
    }
    out.push_str(rest);
    out
}

fn strip_nested_tags(input: &str) -> String {
    if !input.contains('<') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn normalize_inline_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Extracts a case-insensitive XML attribute supporting both double-quoted (`"..."`) and
/// single-quoted (`'...'`) values.
fn extract_xml_attr(tag_header: &str, attr_name: &str) -> Option<String> {
    let lower = tag_header.to_ascii_lowercase();
    let needle = attr_name.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find(&needle) {
        let start = search_from + rel;
        let prev_ok = start == 0
            || matches!(
                lower.as_bytes()[start - 1],
                b' ' | b'\t' | b'\r' | b'\n'
            );
        let after = start + needle.len();
        if !prev_ok {
            search_from = after;
            continue;
        }
        let rest_orig = &tag_header[after..];
        let trimmed = rest_orig.trim_start();
        let Some(after_eq) = trimmed.strip_prefix('=') else {
            search_from = after;
            continue;
        };
        let after_eq = after_eq.trim_start();
        let quote = after_eq.as_bytes().first().copied()?;
        if quote != b'"' && quote != b'\'' {
            search_from = after;
            continue;
        }
        let value_rest = &after_eq[1..];
        let end = value_rest.find(quote as char)?;
        return Some(unescape_xml_entities(&value_rest[..end]));
    }
    None
}

/// Finds the header slice inside the first opening tag `<tag_name ...>` (case-insensitive).
fn find_first_tag_header<'a>(xml: &'a str, lower: &str, tag_name: &str) -> Option<&'a str> {
    let needle = format!("<{tag_name}");
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find(&needle) {
        let start = cursor + rel;
        let after_name = start + needle.len();
        let next_byte = lower.as_bytes().get(after_name).copied();
        if !matches!(next_byte, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            cursor = after_name;
            continue;
        }
        let rel_gt = lower[after_name..].find('>')?;
        return Some(&xml[after_name..after_name + rel_gt]);
    }
    None
}

/// Parses a Windows Toast XML payload into a [`ParsedToast`].
pub fn parse_toast_xml(xml: &str) -> ParsedToast {
    let mut parsed = ParsedToast {
        activation_type: "foreground".to_string(),
        ..ParsedToast::default()
    };
    if xml.trim().is_empty() {
        return parsed;
    }

    let lower = xml.to_ascii_lowercase();

    // 1. `<toast launch="..." activationType="..." scenario="...">`
    if let Some(header) = find_first_tag_header(xml, &lower, "toast") {
        if let Some(launch) = extract_xml_attr(header, "launch") {
            parsed.launch = launch.trim().to_string();
        }
        if let Some(act_ty) = extract_xml_attr(header, "activationType") {
            let trimmed = act_ty.trim();
            if !trimmed.is_empty() {
                parsed.activation_type = trimmed.to_string();
            }
        }
        if let Some(scenario) = extract_xml_attr(header, "scenario") {
            parsed.scenario = scenario.trim().to_string();
        }
    }

    // 2. `<binding template="...">`
    if let Some(header) = find_first_tag_header(xml, &lower, "binding")
        && let Some(template) = extract_xml_attr(header, "template")
    {
        parsed.template = template.trim().to_string();
    }

    // 3. `<header title="..." id="..."/>`
    if let Some(header) = find_first_tag_header(xml, &lower, "header") {
        if let Some(title) = extract_xml_attr(header, "title")
            && !title.trim().is_empty()
        {
            parsed.header_group = title.trim().to_string();
        } else if let Some(id) = extract_xml_attr(header, "id")
            && !id.trim().is_empty()
        {
            parsed.header_group = id.trim().to_string();
        }
    }

    // 4. `<text ...>...</text>` (skipping self-closing `<text/>`, separating attribution).
    let mut parts: Vec<String> = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel_start) = lower[cursor..].find("<text") {
        let tag_start = cursor + rel_start;
        let after_name = tag_start + 5;
        let next_byte = lower.as_bytes().get(after_name).copied();
        if !matches!(next_byte, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            cursor = after_name;
            continue;
        }
        let Some(rel_gt) = lower[after_name..].find('>') else {
            break;
        };
        let open_end = after_name + rel_gt;
        if xml.as_bytes().get(open_end.saturating_sub(1)) == Some(&b'/') {
            cursor = open_end + 1;
            continue;
        }
        let header = &xml[after_name..open_end];
        let is_attribution = extract_xml_attr(header, "placement")
            .is_some_and(|p| p.eq_ignore_ascii_case("attribution"));

        let content_start = open_end + 1;
        let Some(rel_close) = lower[content_start..].find("</text>") else {
            break;
        };
        let content_end = content_start + rel_close;
        let stripped = strip_nested_tags(&xml[content_start..content_end]);
        let decoded = unescape_xml_entities(&stripped);
        let cleaned = normalize_inline_whitespace(&decoded);
        if !cleaned.is_empty() {
            if is_attribution {
                if parsed.attribution.is_empty() {
                    parsed.attribution = cleaned;
                }
            } else {
                parts.push(cleaned);
            }
        }
        cursor = content_end + 7;
    }

    match parts.len() {
        0 => {}
        1 => {
            parsed.title = parts.remove(0);
        }
        _ => {
            parsed.title = parts.remove(0);
            parsed.body = parts.join(" · ");
        }
    }

    // 5. `<image ... src="..."/>`: prefer `placement="appLogoOverride"`, else first non-`hero`.
    let mut fallback_img: Option<String> = None;
    let mut img_cursor = 0usize;
    while let Some(rel_start) = lower[img_cursor..].find("<image") {
        let tag_start = img_cursor + rel_start;
        let after_name = tag_start + 6;
        let next_byte = lower.as_bytes().get(after_name).copied();
        if !matches!(next_byte, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            img_cursor = after_name;
            continue;
        }
        let Some(rel_gt) = lower[after_name..].find('>') else {
            break;
        };
        let open_end = after_name + rel_gt;
        let header = &xml[after_name..open_end];
        if let Some(src) = extract_xml_attr(header, "src")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            let placement = extract_xml_attr(header, "placement").unwrap_or_default();
            if placement.eq_ignore_ascii_case("appLogoOverride") {
                parsed.app_logo = Some(src);
                break;
            }
            if !placement.eq_ignore_ascii_case("hero") && fallback_img.is_none() {
                fallback_img = Some(src);
            }
        }
        img_cursor = open_end + 1;
    }
    if parsed.app_logo.is_none() {
        parsed.app_logo = fallback_img;
    }

    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_toast_generic_with_attributes_entities_header_and_logo_override() {
        let xml = r#"<toast launch="https://example.com/msg?a=1&amp;b=2" activationType="protocol" scenario="reminder">
            <header id="team-chat" title="Team Chat" arguments="open-chat"/>
            <visual>
                <binding template="ToastGeneric">
                    <text id="1">Build &amp; Tests &lt;CI&gt;</text>
                    <text id="2">All 42 specs passed &#x2713;</text>
                    <text placement="attribution">通过 Microsoft Edge</text>
                    <text/>
                    <text>Branch: <b>main</b></text>
                    <image placement="hero" src="file:///C:/hero.png"/>
                    <image placement="appLogoOverride" hint-crop="circle" src="file:///C:/Users/demo/avatar.png"/>
                </binding>
            </visual>
        </toast>"#;

        let parsed = parse_toast_xml(xml);
        assert_eq!(parsed.template, "ToastGeneric");
        assert_eq!(parsed.title, "Build & Tests <CI>");
        assert_eq!(parsed.body, "All 42 specs passed ✓ · Branch: main");
        assert_eq!(parsed.attribution, "通过 Microsoft Edge");
        assert_eq!(parsed.launch, "https://example.com/msg?a=1&b=2");
        assert_eq!(parsed.activation_type, "protocol");
        assert_eq!(parsed.scenario, "reminder");
        assert_eq!(
            parsed.app_logo.as_deref(),
            Some("file:///C:/Users/demo/avatar.png")
        );
        assert_eq!(parsed.header_group, "Team Chat");
    }

    #[test]
    fn parses_toast_text02_with_default_foreground_activation() {
        let xml = r#"<toast launch="action=viewConversation&amp;id=99">
            <visual>
                <binding template="ToastText02">
                    <text id="1">New Message</text>
                    <text id="2">Are we still on for 3:00 PM?</text>
                </binding>
            </visual>
        </toast>"#;

        let parsed = parse_toast_xml(xml);
        assert_eq!(parsed.template, "ToastText02");
        assert_eq!(parsed.title, "New Message");
        assert_eq!(parsed.body, "Are we still on for 3:00 PM?");
        assert_eq!(parsed.launch, "action=viewConversation&id=99");
        assert_eq!(parsed.activation_type, "foreground");
        assert_eq!(parsed.app_logo, None);
    }

    #[test]
    fn parses_toast_image_and_text02_and_single_quoted_entities() {
        let xml = r#"<TOAST launch='open:chat?from=&apos;alice&apos;&amp;raw=&amp;lt;' activationType='background'>
            <VISUAL>
                <BINDING template='ToastImageAndText02'>
                    <IMAGE id='1' src='file:///C:/icons/alice.png' alt='Alice'/>
                    <TEXT id='1'>Alice &#38; Bob</TEXT>
                    <TEXT id='2'>&quot;Meeting moved&quot; to Room 4</TEXT>
                </BINDING>
            </VISUAL>
        </TOAST>"#;

        let parsed = parse_toast_xml(xml);
        assert_eq!(parsed.template, "ToastImageAndText02");
        assert_eq!(parsed.title, "Alice & Bob");
        assert_eq!(parsed.body, "\"Meeting moved\" to Room 4");
        assert_eq!(parsed.launch, "open:chat?from='alice'&raw=&lt;");
        assert_eq!(parsed.activation_type, "background");
        assert_eq!(
            parsed.app_logo.as_deref(),
            Some("file:///C:/icons/alice.png")
        );
    }

    #[test]
    fn malformed_and_empty_xml_degrade_safely() {
        let empty = parse_toast_xml("");
        assert_eq!(empty.activation_type, "foreground");
        assert!(empty.title.is_empty());

        let partial = parse_toast_xml("<toast><visual><text>Unclosed");
        assert!(partial.title.is_empty());
        assert_eq!(partial.activation_type, "foreground");
    }
}
