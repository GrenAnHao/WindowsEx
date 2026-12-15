use rune_script::Value;
use rune_script::runtime::{Object, Ref};
use shell_widget_ir::{
    CallbackToken, CrossAlign, FontRole, KeyedWidgetNode, MAX_WIDGET_CHART_ITEMS,
    MAX_WIDGET_CHILDREN_PER_CONTAINER, MAX_WIDGET_IR_DEPTH, MAX_WIDGET_IR_TOTAL_NODES,
    MAX_WIDGET_STRING_BYTES, SemanticRole, SfSymbol, WidgetBackground, WidgetManifest, WidgetNode,
    WidgetSize, WidgetTree, contains_forbidden_emoji,
};

use crate::host::HostLogBuffer;

/// Strictly decodes and validates a Rune `Value` into a declarative [`WidgetTree`].
pub fn decode_widget_tree(
    val: Value,
    manifest: &WidgetManifest,
    size: WidgetSize,
    instance_id: u64,
    generation: u64,
    logs: &HostLogBuffer,
) -> Result<WidgetTree, String> {
    let raw_clone = val.clone();
    let (background, next_refresh_secs, smart_relevance_score, skeleton_loading, root_val) = {
        let obj = rune_script::from_value::<Ref<Object>>(val)
            .map_err(|_| "render(ctx) must return an Object (or ui::tree(...))".to_string())?;

        let background = obj
            .get("background")
            .and_then(|v| rune_script::from_value::<Ref<Object>>(v.clone()).ok())
            .map(|bg| decode_background(&bg))
            .unwrap_or(WidgetBackground::SystemGlass);

        let next_refresh_secs = read_i64(&obj, "next_refresh_secs")
            .map(|s| s.clamp(1, 86_400) as u64)
            .unwrap_or(manifest.default_refresh_secs.clamp(1, 86_400));
        let smart_relevance_score = read_f32(&obj, "relevance")
            .unwrap_or(0.5)
            .clamp(0.0, 1.0);
        let skeleton_loading = read_bool(&obj, "skeleton").unwrap_or(false);
        let root_val = obj.get("root").cloned().unwrap_or(raw_clone);
        (
            background,
            next_refresh_secs,
            smart_relevance_score,
            skeleton_loading,
            root_val,
        )
    };
    let mut ctx = DecodeCtx {
        instance_id,
        generation,
        logs,
        remaining_nodes: MAX_WIDGET_IR_TOTAL_NODES,
    };
    let root = decode_node_value(root_val, &mut ctx, 0)?;

    let mut tree = WidgetTree {
        manifest_id: manifest.id.clone(),
        size,
        background,
        root,
        next_refresh_secs,
        smart_relevance_score,
        skeleton_loading,
    };
    tree.sanitize();
    Ok(tree)
}

struct DecodeCtx<'a> {
    instance_id: u64,
    generation: u64,
    logs: &'a HostLogBuffer,
    remaining_nodes: usize,
}

fn decode_background(bg: &Object) -> WidgetBackground {
    let kind = read_string(bg, "kind").unwrap_or_else(|| "glass".to_string());
    match kind.as_str() {
        "gradient" => WidgetBackground::Gradient {
            from_rgb: read_rgb(bg, "from").unwrap_or([36, 98, 210]),
            to_rgb: read_rgb(bg, "to").unwrap_or([24, 52, 136]),
            angle_deg: read_f32(bg, "angle").unwrap_or(150.0),
        },
        "solid" => WidgetBackground::SolidRgb(read_rgb(bg, "rgb").unwrap_or([32, 34, 42])),
        "photo" => WidgetBackground::PhotoPalette {
            theme_id: read_string(bg, "theme_id").unwrap_or_else(|| "sunset".to_string()),
            scrim_alpha: read_f32(bg, "scrim_alpha").unwrap_or(0.32).clamp(0.0, 0.85),
        },
        "local_photo" => WidgetBackground::LocalPhoto {
            path: read_string(bg, "path").unwrap_or_default(),
            fallback_theme_id: read_string(bg, "fallback_theme_id")
                .unwrap_or_else(|| "sunset".to_string()),
            scrim_alpha: read_f32(bg, "scrim_alpha").unwrap_or(0.42).clamp(0.0, 0.85),
        },
        _ => WidgetBackground::SystemGlass,
    }
}

fn decode_node_value(
    val: Value,
    ctx: &mut DecodeCtx<'_>,
    depth: usize,
) -> Result<KeyedWidgetNode, String> {
    if depth > MAX_WIDGET_IR_DEPTH {
        return Err(format!(
            "widget node tree exceeded maximum nesting depth ({MAX_WIDGET_IR_DEPTH})"
        ));
    }
    if ctx.remaining_nodes == 0 {
        return Err(format!(
            "widget node tree exceeded maximum total node budget ({MAX_WIDGET_IR_TOTAL_NODES})"
        ));
    }
    ctx.remaining_nodes -= 1;
    let obj = rune_script::from_value::<Ref<Object>>(val)
        .map_err(|_| "each widget node must be an Object".to_string())?;
    let kind = read_string(&obj, "kind").ok_or_else(|| "widget node missing `kind`".to_string())?;
    let key = read_string(&obj, "key").unwrap_or_else(|| format!("{kind}_{depth}"));

    let node = match kind.to_ascii_lowercase().as_str() {
        "column" | "col" => decode_container(&obj, ctx, depth, true)?,
        "row" => decode_container(&obj, ctx, depth, false)?,
        "zstack" => WidgetNode::ZStack {
            children: decode_children(&obj, ctx, depth)?,
        },
        "spacer" => WidgetNode::Spacer {
            min_dip: read_f32(&obj, "min").unwrap_or(0.0).clamp(0.0, 1024.0),
        },
        "section" | "card_section" => decode_section(&obj, ctx, depth)?,
        "text" => decode_text(&obj, ctx),
        "icon" => decode_icon(&obj, ctx),
        "image" => decode_image(&obj, ctx),
        "button" => decode_button(&obj, ctx),
        "toggle" => decode_toggle(&obj, ctx),
        "notepad" => decode_notepad(&obj, ctx),
        "ring" | "progress_ring" => decode_ring(&obj),
        "gauge" | "linear_gauge" => WidgetNode::LinearGauge {
            value_01: read_f32(&obj, "value").unwrap_or(0.0).clamp(0.0, 1.0),
            height_dip: read_f32(&obj, "height").unwrap_or(6.0).clamp(3.0, 16.0),
            role: read_role(&obj, "role", SemanticRole::Accent),
        },
        "sparkline" => WidgetNode::Sparkline {
            points: read_f32_vec(&obj, "points"),
            height_dip: read_f32(&obj, "height").unwrap_or(44.0).clamp(16.0, 160.0),
            role: read_role(&obj, "role", SemanticRole::Accent),
            show_area: read_bool(&obj, "show_area").unwrap_or(true),
        },
        "bars" | "bar_chart" => WidgetNode::BarChart {
            values: read_f32_vec(&obj, "values"),
            labels: read_str_vec(&obj, "labels"),
            height_dip: read_f32(&obj, "height").unwrap_or(48.0).clamp(18.0, 160.0),
            role: read_role(&obj, "role", SemanticRole::Accent),
        },
        "clock" | "analog_clock" => WidgetNode::AnalogClock {
            hour: read_i64(&obj, "hour").unwrap_or(9).rem_euclid(12) as u8,
            minute: read_i64(&obj, "minute").unwrap_or(41).rem_euclid(60) as u8,
            second: read_i64(&obj, "second").unwrap_or(0).rem_euclid(60) as u8,
            diameter_dip: read_f32(&obj, "diameter").unwrap_or(96.0).clamp(36.0, 260.0),
            show_seconds: read_bool(&obj, "show_seconds").unwrap_or(true),
            dial_style: read_string(&obj, "dial_style").unwrap_or_else(|| "auto".to_string()),
            sweep_seconds: read_bool(&obj, "sweep_seconds").unwrap_or(true),
            live: read_bool(&obj, "live").unwrap_or(true),
        },
        "calendar_grid" => WidgetNode::CalendarGrid {
            year: read_i64(&obj, "year").unwrap_or(2026).clamp(1970, 2100) as u16,
            month: read_i64(&obj, "month").unwrap_or(1).clamp(1, 12) as u8,
            today: read_i64(&obj, "today").unwrap_or(1).clamp(0, 31) as u8,
            first_weekday_sun0: read_i64(&obj, "first_weekday").unwrap_or(0).rem_euclid(7) as u8,
            days_in_month: read_i64(&obj, "days_in_month").unwrap_or(30).clamp(28, 31) as u8,
            compact: read_bool(&obj, "compact").unwrap_or(false),
        },
        "temp_bar" => {
            let low = read_f32(&obj, "low_01").unwrap_or(0.2).clamp(0.0, 1.0);
            let high = read_f32(&obj, "high_01").unwrap_or(0.8).clamp(low, 1.0);
            WidgetNode::TempRangeBar {
                low_01: low,
                high_01: high,
                current_01: read_f32(&obj, "current_01").map(|v| v.clamp(0.0, 1.0)),
            }
        }
        "badge" => decode_badge(&obj, ctx),
        "divider" => WidgetNode::Divider,
        "skeleton" => WidgetNode::Skeleton {
            width_dip: read_f32(&obj, "width").map(|w| w.clamp(12.0, 1024.0)),
            height_dip: read_f32(&obj, "height").unwrap_or(14.0).clamp(8.0, 120.0),
            radius_dip: read_f32(&obj, "radius").unwrap_or(6.0).clamp(2.0, 20.0),
        },
        "scrollview" | "scroll" | "textinput" | "input" => {
            return Err(format!("forbidden widget node `{kind}` violates Apple HIG widget rules"));
        }
        other => return Err(format!("unknown widget node kind `{other}`")),
    };

    Ok(KeyedWidgetNode::new(key, node))
}

fn decode_container(
    obj: &Object,
    ctx: &mut DecodeCtx<'_>,
    depth: usize,
    is_column: bool,
) -> Result<WidgetNode, String> {
    let gap_dip = read_f32(obj, "gap").unwrap_or(6.0).clamp(0.0, 256.0);
    let padding_dip = read_f32(obj, "pad").unwrap_or(0.0).clamp(0.0, 256.0);
    let align = read_string(obj, "align")
        .and_then(|s| CrossAlign::from_str_name(&s))
        .unwrap_or(CrossAlign::Start);
    let children = decode_children(obj, ctx, depth)?;
    if is_column {
        Ok(WidgetNode::Column {
            gap_dip,
            padding_dip,
            align,
            children,
        })
    } else {
        Ok(WidgetNode::Row {
            gap_dip,
            padding_dip,
            align,
            children,
        })
    }
}

fn decode_children(
    obj: &Object,
    ctx: &mut DecodeCtx<'_>,
    depth: usize,
) -> Result<Vec<KeyedWidgetNode>, String> {
    let Some(raw) = obj.get("children") else {
        return Ok(Vec::new());
    };
    let list = rune_script::from_value::<Ref<rune_script::runtime::Vec>>(raw.clone())
        .map_err(|_| "node.children must be an array".to_string())?;
    if list.len() > MAX_WIDGET_CHILDREN_PER_CONTAINER {
        return Err(format!(
            "node.children exceeded maximum {MAX_WIDGET_CHILDREN_PER_CONTAINER} items"
        ));
    }
    let child_vals: Vec<Value> = list.iter().cloned().collect();
    drop(list);
    let mut out = Vec::with_capacity(child_vals.len());
    for child in child_vals {
        out.push(decode_node_value(child, ctx, depth + 1)?);
    }
    Ok(out)
}

fn decode_section(
    obj: &Object,
    ctx: &mut DecodeCtx<'_>,
    depth: usize,
) -> Result<WidgetNode, String> {
    let radius_dip = read_f32(obj, "radius").unwrap_or(8.0).clamp(2.0, 18.0);
    let padding_dip = read_f32(obj, "pad").unwrap_or(8.0).clamp(2.0, 24.0);
    let role = read_role(obj, "role", SemanticRole::PlatterFill);
    let child_val = obj
        .get("child")
        .cloned()
        .ok_or_else(|| "section node requires `child`".to_string())?;
    let child = decode_node_value(child_val, ctx, depth + 1)?;
    Ok(WidgetNode::CardSection {
        radius_dip,
        padding_dip,
        role,
        child: Box::new(child),
    })
}

fn decode_text(obj: &Object, ctx: &DecodeCtx<'_>) -> WidgetNode {
    let value = read_string(obj, "value").unwrap_or_default();
    if contains_forbidden_emoji(&value) {
        ctx.logs
            .push_warn("ir", format!("forbidden emoji/PUA in text: `{value}`"));
    }
    let font = read_string(obj, "font")
        .and_then(|s| FontRole::from_str_name(&s))
        .unwrap_or(FontRole::Body);
    let raw_size = read_f32(obj, "size").unwrap_or_else(|| font.default_size_dip());
    if raw_size < 11.0 {
        ctx.logs.push_warn(
            "ir",
            format!("text size {raw_size:.1} below HIG 11.0 DIP legibility floor; clamped to 11.0"),
        );
    }
    WidgetNode::Text {
        value,
        font,
        size_dip: raw_size.clamp(11.0, 96.0),
        bold: read_bool(obj, "bold").unwrap_or(false),
        tabular_nums: read_bool(obj, "tabular").unwrap_or(false),
        max_lines: read_i64(obj, "max_lines").unwrap_or(1).clamp(1, 6) as u8,
        role: read_role(obj, "role", SemanticRole::Primary),
    }
}

fn decode_icon(obj: &Object, ctx: &DecodeCtx<'_>) -> WidgetNode {
    let sym_name = read_string(obj, "symbol").unwrap_or_else(|| "sparkles".to_string());
    let symbol = SfSymbol::from_name(&sym_name).unwrap_or_else(|| {
        ctx.logs
            .push_warn("ir", format!("unknown SF symbol `{sym_name}`"));
        SfSymbol::Sparkles
    });
    WidgetNode::Icon {
        symbol,
        size_dip: read_f32(obj, "size").unwrap_or(16.0).clamp(10.0, 64.0),
        role: read_role(obj, "role", SemanticRole::Primary),
    }
}

fn decode_image(obj: &Object, ctx: &DecodeCtx<'_>) -> WidgetNode {
    let source = read_string(obj, "source").unwrap_or_default();
    let width_dip = read_f32(obj, "w").unwrap_or(40.0).clamp(16.0, 256.0);
    let height_dip = read_f32(obj, "h").unwrap_or(40.0).clamp(16.0, 256.0);
    let radius_dip = read_f32(obj, "radius").unwrap_or(8.0).clamp(0.0, 48.0);
    let fallback_icon = read_string(obj, "fallback")
        .filter(|s| !s.trim().is_empty())
        .map(|s| {
            SfSymbol::from_name(&s).unwrap_or_else(|| {
                ctx.logs
                    .push_warn("ir", format!("unknown SF symbol `{s}`"));
                SfSymbol::MusicNote
            })
        });
    WidgetNode::Image {
        source,
        width_dip,
        height_dip,
        radius_dip,
        fallback_icon,
    }
}

fn decode_button(obj: &Object, ctx: &DecodeCtx<'_>) -> WidgetNode {
    let label = read_string(obj, "label").unwrap_or_else(|| "Action".to_string());
    if contains_forbidden_emoji(&label) {
        ctx.logs
            .push_warn("ir", format!("forbidden emoji/PUA in button `{label}`"));
    }
    let icon = read_string(obj, "symbol").and_then(|s| SfSymbol::from_name(&s));
    let slot_id = read_string(obj, "slot_id").unwrap_or_else(|| label.clone());
    let raw_w = read_f32(obj, "min_w").unwrap_or(28.0);
    let raw_h = read_f32(obj, "min_h").unwrap_or(28.0);
    if raw_w < 24.0 || raw_h < 24.0 {
        ctx.logs.push_warn(
            "ir",
            format!("button `{slot_id}` hit size {raw_w:.1}x{raw_h:.1} below HIG 24x24 DIP; clamped"),
        );
    }
    WidgetNode::Button {
        label,
        icon,
        token: CallbackToken::new(ctx.instance_id, ctx.generation, slot_id),
        min_width_dip: raw_w.clamp(24.0, 512.0),
        min_height_dip: raw_h.clamp(24.0, 256.0),
        role: read_role(obj, "role", SemanticRole::Accent),
        pill: read_bool(obj, "pill").unwrap_or(true),
    }
}

fn decode_toggle(obj: &Object, ctx: &DecodeCtx<'_>) -> WidgetNode {
    let label = read_string(obj, "label").unwrap_or_else(|| "Item".to_string());
    if contains_forbidden_emoji(&label) {
        ctx.logs
            .push_warn("ir", format!("forbidden emoji/PUA in toggle `{label}`"));
    }
    let slot_id = read_string(obj, "slot_id").unwrap_or_else(|| label.clone());
    WidgetNode::Toggle {
        label,
        checked: read_bool(obj, "checked").unwrap_or(false),
        token: CallbackToken::new(ctx.instance_id, ctx.generation, slot_id),
    }
}

fn decode_notepad(obj: &Object, ctx: &DecodeCtx<'_>) -> WidgetNode {
    let text = read_string(obj, "text").unwrap_or_default();
    let placeholder = read_string(obj, "placeholder").unwrap_or_default();
    let slot_id = read_string(obj, "slot_id").unwrap_or_else(|| "save_note".to_string());
    let title = read_string(obj, "title").unwrap_or_default();
    if contains_forbidden_emoji(&title) {
        ctx.logs.push_warn(
            "ir",
            format!("forbidden emoji/PUA in notepad title `{title}`"),
        );
    }
    let compact = read_bool(obj, "compact").unwrap_or(false);
    let show_copy = read_bool(obj, "show_copy").unwrap_or(false);
    let show_clear = read_bool(obj, "show_clear").unwrap_or(false);
    let copied = read_bool(obj, "copied").unwrap_or(false);
    let copy_token = show_copy.then(|| {
        let s = read_string(obj, "copy_slot").unwrap_or_else(|| "note_copy".to_string());
        CallbackToken::new(ctx.instance_id, ctx.generation, s)
    });
    let clear_token = show_clear.then(|| {
        let s = read_string(obj, "clear_slot").unwrap_or_else(|| "note_clear".to_string());
        CallbackToken::new(ctx.instance_id, ctx.generation, s)
    });
    let raw_fs = read_f32(obj, "font_size").unwrap_or(12.5);
    if raw_fs < 11.0 {
        ctx.logs.push_warn(
            "ir",
            format!("notepad font_size {raw_fs:.1} below HIG 11.0 DIP legibility floor; clamped to 11.0"),
        );
    }
    WidgetNode::NotePad {
        text,
        placeholder,
        slot_id,
        font_size_dip: raw_fs.clamp(11.0, 24.0),
        min_height_dip: read_f32(obj, "min_h").unwrap_or(72.0).clamp(36.0, 280.0),
        role: read_role(obj, "role", SemanticRole::Primary),
        title,
        compact,
        show_copy,
        show_clear,
        copied,
        copy_token,
        clear_token,
    }
}

fn decode_badge(obj: &Object, ctx: &DecodeCtx<'_>) -> WidgetNode {
    let text = read_string(obj, "text").unwrap_or_default();
    if contains_forbidden_emoji(&text) {
        ctx.logs
            .push_warn("ir", format!("forbidden emoji/PUA in badge `{text}`"));
    }
    WidgetNode::Badge {
        text,
        icon: read_string(obj, "symbol").and_then(|s| SfSymbol::from_name(&s)),
        role: read_role(obj, "role", SemanticRole::Accent),
    }
}

fn decode_ring(obj: &Object) -> WidgetNode {
    WidgetNode::ProgressRing {
        value_01: read_f32(obj, "value").unwrap_or(0.0).clamp(0.0, 1.0),
        diameter_dip: read_f32(obj, "diameter").unwrap_or(44.0).clamp(20.0, 120.0),
        stroke_dip: read_f32(obj, "stroke").unwrap_or(4.5).clamp(2.0, 12.0),
        role: read_role(obj, "role", SemanticRole::Accent),
        center_label: read_string(obj, "center_label"),
        center_icon: read_string(obj, "center_icon").and_then(|s| SfSymbol::from_name(&s)),
    }
}

fn read_role(obj: &Object, key: &str, default: SemanticRole) -> SemanticRole {
    read_string(obj, key)
        .and_then(|s| SemanticRole::from_str_name(&s))
        .unwrap_or(default)
}

fn clamp_utf8_slice(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn read_string(obj: &Object, key: &str) -> Option<String> {
    let v = obj.get(key)?;
    rune_script::from_value::<Ref<str>>(v.clone())
        .ok()
        .map(|s| clamp_utf8_slice(&s, MAX_WIDGET_STRING_BYTES))
}

fn read_bool(obj: &Object, key: &str) -> Option<bool> {
    let v = obj.get(key)?;
    rune_script::from_value::<bool>(v.clone()).ok()
}

fn read_i64(obj: &Object, key: &str) -> Option<i64> {
    let v = obj.get(key)?;
    rune_script::from_value::<i64>(v.clone()).ok()
}

fn read_f32(obj: &Object, key: &str) -> Option<f32> {
    let v = obj.get(key)?;
    rune_script::from_value::<f64>(v.clone())
        .ok()
        .filter(|n| n.is_finite())
        .map(|n| n as f32)
        .filter(|n| n.is_finite())
        .or_else(|| {
            rune_script::from_value::<i64>(v.clone())
                .ok()
                .map(|n| n as f32)
                .filter(|n| n.is_finite())
        })
}

fn read_rgb(obj: &Object, key: &str) -> Option<[u8; 3]> {
    let v = obj.get(key)?;
    let vec = rune_script::from_value::<Ref<rune_script::runtime::Vec>>(v.clone()).ok()?;
    if vec.len() != 3 {
        return None;
    }
    let r = rune_script::from_value::<i64>(vec[0].clone()).ok()?;
    let g = rune_script::from_value::<i64>(vec[1].clone()).ok()?;
    let b = rune_script::from_value::<i64>(vec[2].clone()).ok()?;
    Some([
        r.clamp(0, 255) as u8,
        g.clamp(0, 255) as u8,
        b.clamp(0, 255) as u8,
    ])
}

fn read_f32_vec(obj: &Object, key: &str) -> Vec<f32> {
    let Some(v) = obj.get(key) else {
        return Vec::new();
    };
    let Ok(iter) = rune_script::from_value::<Ref<rune_script::runtime::Vec>>(v.clone()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(iter.len().min(MAX_WIDGET_CHART_ITEMS));
    for item in iter.iter().take(MAX_WIDGET_CHART_ITEMS) {
        let parsed = rune_script::from_value::<f64>(item.clone())
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| n as f32)
            .or_else(|| {
                rune_script::from_value::<i64>(item.clone())
                    .ok()
                    .map(|n| n as f32)
            })
            .filter(|n| n.is_finite())
            .map(|n| n.clamp(-1.0e6, 1.0e6))
            .unwrap_or(0.0);
        out.push(parsed);
    }
    out
}

fn read_str_vec(obj: &Object, key: &str) -> Vec<String> {
    let Some(v) = obj.get(key) else {
        return Vec::new();
    };
    let Ok(iter) = rune_script::from_value::<Ref<rune_script::runtime::Vec>>(v.clone()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(iter.len().min(MAX_WIDGET_CHART_ITEMS));
    for item in iter.iter().take(MAX_WIDGET_CHART_ITEMS) {
        if let Ok(s) = rune_script::from_value::<Ref<str>>(item.clone()) {
            out.push(clamp_utf8_slice(&s, 256));
        }
    }
    out
}
