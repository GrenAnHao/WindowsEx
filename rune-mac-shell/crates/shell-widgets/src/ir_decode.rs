use rune_script::Value;
use rune_script::runtime::Object;
use shell_widget_ir::{
    CallbackToken, CrossAlign, FontRole, KeyedWidgetNode, MAX_WIDGET_CHART_ITEMS,
    MAX_WIDGET_CHILDREN_PER_CONTAINER, MAX_WIDGET_IR_DEPTH, MAX_WIDGET_IR_TOTAL_NODES, SemanticRole,
    SfSymbol, WidgetBackground, WidgetManifest, WidgetNode, WidgetSize, WidgetTree,
    contains_forbidden_emoji,
};

use crate::dsl::{ArenaKind, DslArena, DslSlot, decode_bg_idx, decode_node_idx, is_tree_handle, opt_bool, opt_f32, opt_i64, opt_role, opt_str};
use crate::host::HostLogBuffer;

/// Strictly decodes and validates a Rune `Value` (`DslArena` handle fast path or raw `Object`) into [`WidgetTree`].
pub fn decode_widget_tree(
    val: Value, arena: &mut DslArena, manifest: &WidgetManifest, size: WidgetSize, instance_id: u64, generation: u64, logs: &HostLogBuffer,
) -> Result<WidgetTree, String> {
    let def_refresh = manifest.default_refresh_secs.clamp(1, 86_400);
    let tag = arena.eval_tag;
    let (background, next_refresh_secs, smart_relevance_score, skeleton_loading, root_slot) =
        if is_tree_handle(&val, tag) {
            let td = arena.tree.take().ok_or_else(|| "render(ctx) returned empty tree handle".to_string())?;
            (td.background, td.next_refresh_secs.unwrap_or(def_refresh), td.smart_relevance_score, td.skeleton_loading, td.root)
        } else if let Some(idx) = decode_node_idx(&val, tag) {
            (WidgetBackground::SystemGlass, def_refresh, 0.5, false, DslSlot::Fast(idx))
        } else if let Ok(obj) = val.borrow_ref::<Object>() {
            (
                obj.get("background").map(|v| decode_background_val(v, arena)).unwrap_or(WidgetBackground::SystemGlass),
                opt_i64(&obj, "next_refresh_secs").map_or(def_refresh, |s| s.clamp(1, 86_400) as u64),
                opt_f32(&obj, "relevance").unwrap_or(0.5).clamp(0.0, 1.0),
                opt_bool(&obj, "skeleton", false),
                DslSlot::Raw(obj.get("root").cloned().unwrap_or_else(|| val.clone())),
            )
        } else {
            return Err("render(ctx) must return an Object (or ui::tree(...))".into());
        };
    drop(val);

    let mut ctx = DecodeCtx { instance_id, generation, logs, remaining_nodes: MAX_WIDGET_IR_TOTAL_NODES, used_raw: false };
    let root = decode_slot(root_slot, arena, &mut ctx, 0, false)?;
    let mut tree = WidgetTree { manifest_id: manifest.id.clone(), size, background, root, next_refresh_secs: next_refresh_secs.clamp(1, 86_400), smart_relevance_score, skeleton_loading };
    if ctx.used_raw { tree.sanitize(); } else { tree.background.sanitize(); }
    Ok(tree)
}

#[inline]
pub(crate) fn f64_opt_finite(v: f64) -> Option<f32> { v.is_finite().then_some(v as f32).filter(|n| n.is_finite()) }

pub(crate) fn decode_background_obj(bg: &Object) -> WidgetBackground {
    match opt_str(bg, "kind").as_deref().unwrap_or("glass") {
        "gradient" => WidgetBackground::Gradient {
            from_rgb: read_rgb(bg, "from").unwrap_or([36, 98, 210]), to_rgb: read_rgb(bg, "to").unwrap_or([24, 52, 136]),
            angle_deg: opt_f32(bg, "angle").unwrap_or(150.0),
        },
        "solid" => WidgetBackground::SolidRgb(read_rgb(bg, "rgb").unwrap_or([32, 34, 42])),
        "photo" => WidgetBackground::PhotoPalette {
            theme_id: opt_str(bg, "theme_id").unwrap_or_else(|| "sunset".into()),
            scrim_alpha: opt_f32(bg, "scrim_alpha").unwrap_or(0.32).clamp(0.0, 0.85),
        },
        "local_photo" => WidgetBackground::LocalPhoto {
            path: opt_str(bg, "path").unwrap_or_default(),
            fallback_theme_id: opt_str(bg, "fallback_theme_id").unwrap_or_else(|| "sunset".into()),
            scrim_alpha: opt_f32(bg, "scrim_alpha").unwrap_or(0.42).clamp(0.0, 0.85),
        },
        _ => WidgetBackground::SystemGlass,
    }
}

fn decode_background_val(v: &Value, arena: &DslArena) -> WidgetBackground {
    if let Some(bi) = decode_bg_idx(v, arena.eval_tag) { arena.bg_by_idx(bi) }
    else if let Ok(o) = v.borrow_ref::<Object>() { decode_background_obj(&o) }
    else { WidgetBackground::SystemGlass }
}

struct DecodeCtx<'a> { instance_id: u64, generation: u64, logs: &'a HostLogBuffer, remaining_nodes: usize, used_raw: bool }

enum DecodedMeta {
    Col(f32, f32, CrossAlign, u32, u16),
    Row(f32, f32, CrossAlign, u32, u16),
    ZStack(u32, u16),
    Sec(f32, f32, SemanticRole, DslSlot),
}

fn decode_slot(slot: DslSlot, arena: &mut DslArena, ctx: &mut DecodeCtx<'_>, depth: usize, shared: bool) -> Result<KeyedWidgetNode, String> {
    match slot {
        DslSlot::Fast(idx) => {
            if depth > MAX_WIDGET_IR_DEPTH { return Err(format!("widget node tree exceeded maximum nesting depth ({MAX_WIDGET_IR_DEPTH})")); }
            if ctx.remaining_nodes == 0 { return Err(format!("widget node tree exceeded maximum total node budget ({MAX_WIDGET_IR_TOTAL_NODES})")); }
            ctx.remaining_nodes -= 1;
            let (node_shared, key, meta) = {
                let node = arena.nodes.get_mut(idx as usize).ok_or_else(|| "widget node referenced outside sandbox".to_string())?;
                let ns = shared || node.uses > 1;
                let key = if ns { node.key.clone() } else { std::mem::take(&mut node.key) };
                let meta = match &mut node.kind {
                    ArenaKind::Column { gap_dip, padding_dip, align, start, len } => DecodedMeta::Col(*gap_dip, *padding_dip, *align, *start, *len),
                    ArenaKind::Row { gap_dip, padding_dip, align, start, len } => DecodedMeta::Row(*gap_dip, *padding_dip, *align, *start, *len),
                    ArenaKind::ZStack { start, len } => DecodedMeta::ZStack(*start, *len),
                    ArenaKind::Section { radius_dip, padding_dip, role, child } => DecodedMeta::Sec(*radius_dip, *padding_dip, *role, child.clone()),
                    ArenaKind::Leaf(opt) => {
                        let leaf = if ns {
                            opt.clone().ok_or_else(|| "widget node missing leaf payload".to_string())?
                        } else {
                            opt.take().ok_or_else(|| "widget node leaf moved twice".to_string())?
                        };
                        return Ok(KeyedWidgetNode::new(key, leaf));
                    }
                };
                (ns, key, meta)
            };
            let wnode = match meta {
                DecodedMeta::Col(gap_dip, padding_dip, align, start, len) => WidgetNode::Column { gap_dip, padding_dip, align, children: decode_arena_children(start, len, arena, ctx, depth, node_shared)? },
                DecodedMeta::Row(gap_dip, padding_dip, align, start, len) => WidgetNode::Row { gap_dip, padding_dip, align, children: decode_arena_children(start, len, arena, ctx, depth, node_shared)? },
                DecodedMeta::ZStack(start, len) => WidgetNode::ZStack { children: decode_arena_children(start, len, arena, ctx, depth, node_shared)? },
                DecodedMeta::Sec(radius_dip, padding_dip, role, child) => WidgetNode::CardSection { radius_dip, padding_dip, role, child: Box::new(decode_slot(child, arena, ctx, depth + 1, node_shared)?) },
            };
            Ok(KeyedWidgetNode::new(key, wnode))
        }
        DslSlot::Raw(v) => decode_raw_value(v, arena, ctx, depth),
    }
}

fn decode_arena_children(start: u32, len: u16, arena: &mut DslArena, ctx: &mut DecodeCtx<'_>, depth: usize, shared: bool) -> Result<Vec<KeyedWidgetNode>, String> {
    let n = usize::from(len);
    if n > MAX_WIDGET_CHILDREN_PER_CONTAINER {
        return Err(format!("node.children exceeded maximum {MAX_WIDGET_CHILDREN_PER_CONTAINER} items"));
    }
    let mut out = Vec::with_capacity(n);
    for off in 0..n {
        let c_idx = start as usize + off;
        let slot = if shared {
            arena.children.get(c_idx).cloned().ok_or_else(|| "widget child slice out of bounds".to_string())?
        } else {
            let entry = arena.children.get_mut(c_idx).ok_or_else(|| "widget child slice out of bounds".to_string())?;
            std::mem::replace(entry, DslSlot::Fast(u32::MAX))
        };
        out.push(decode_slot(slot, arena, ctx, depth + 1, shared)?);
    }
    Ok(out)
}

#[inline]
pub(crate) fn bind_and_audit_leaf(node: &mut WidgetNode, instance_id: u64, generation: u64, logs: &HostLogBuffer) {
    match node {
        WidgetNode::Text { value, size_dip, .. } => {
            if contains_forbidden_emoji(value) { logs.push_warn("ir", format!("forbidden emoji/PUA in text: `{value}`")); }
            if *size_dip < 11.0 { logs.push_warn("ir", format!("text size {size_dip:.1} below HIG 11.0 DIP legibility floor; clamped to 11.0")); }
            *size_dip = (*size_dip).clamp(11.0, 96.0);
        }
        WidgetNode::Button { label, token, min_width_dip, min_height_dip, .. } => {
            (token.instance_id, token.generation) = (instance_id, generation);
            if contains_forbidden_emoji(label) { logs.push_warn("ir", format!("forbidden emoji/PUA in button `{label}`")); }
            if *min_width_dip < 24.0 || *min_height_dip < 24.0 {
                logs.push_warn("ir", format!("button `{}` hit size {min_width_dip:.1}x{min_height_dip:.1} below HIG 24x24 DIP; clamped", token.slot_id));
            }
            *min_width_dip = (*min_width_dip).clamp(24.0, 512.0);
            *min_height_dip = (*min_height_dip).clamp(24.0, 256.0);
        }
        WidgetNode::Toggle { label, token, .. } => {
            (token.instance_id, token.generation) = (instance_id, generation);
            if contains_forbidden_emoji(label) { logs.push_warn("ir", format!("forbidden emoji/PUA in toggle `{label}`")); }
        }
        WidgetNode::NotePad { title, font_size_dip, copy_token, clear_token, .. } => {
            if contains_forbidden_emoji(title) { logs.push_warn("ir", format!("forbidden emoji/PUA in notepad title `{title}`")); }
            if *font_size_dip < 11.0 { logs.push_warn("ir", format!("notepad font_size {font_size_dip:.1} below HIG 11.0 DIP legibility floor; clamped to 11.0")); }
            *font_size_dip = (*font_size_dip).clamp(11.0, 24.0);
            if let Some(t) = copy_token.as_mut() { (t.instance_id, t.generation) = (instance_id, generation); }
            if let Some(t) = clear_token.as_mut() { (t.instance_id, t.generation) = (instance_id, generation); }
        }
        WidgetNode::Badge { text, .. } if contains_forbidden_emoji(text) => {
            logs.push_warn("ir", format!("forbidden emoji/PUA in badge `{text}`"));
        }
        _ => {}
    }
}

fn decode_raw_value(val: Value, arena: &mut DslArena, ctx: &mut DecodeCtx<'_>, depth: usize) -> Result<KeyedWidgetNode, String> {
    if let Some(idx) = decode_node_idx(&val, arena.eval_tag) { return decode_slot(DslSlot::Fast(idx), arena, ctx, depth, true); }
    ctx.used_raw = true;
    if depth > MAX_WIDGET_IR_DEPTH { return Err(format!("widget node tree exceeded maximum nesting depth ({MAX_WIDGET_IR_DEPTH})")); }
    if ctx.remaining_nodes == 0 { return Err(format!("widget node tree exceeded maximum total node budget ({MAX_WIDGET_IR_TOTAL_NODES})")); }
    ctx.remaining_nodes -= 1;

    let obj = val.borrow_ref::<Object>().map_err(|_| "each widget node must be an Object".to_string())?;
    let kind = opt_str(&obj, "kind").ok_or_else(|| "widget node missing `kind`".to_string())?;
    let key = opt_str(&obj, "key").unwrap_or_else(|| format!("{kind}_{depth}"));
    let align_or = |o: &Object| opt_str(o, "align").and_then(|s| CrossAlign::from_str_name(&s)).unwrap_or(CrossAlign::Start);
    let mut node = match kind.to_ascii_lowercase().as_str() {
        "column" | "col" => WidgetNode::Column { gap_dip: opt_f32(&obj, "gap").unwrap_or(6.0), padding_dip: opt_f32(&obj, "pad").unwrap_or(0.0), align: align_or(&obj), children: decode_raw_children(&obj, arena, ctx, depth)? },
        "row" => WidgetNode::Row { gap_dip: opt_f32(&obj, "gap").unwrap_or(6.0), padding_dip: opt_f32(&obj, "pad").unwrap_or(0.0), align: align_or(&obj), children: decode_raw_children(&obj, arena, ctx, depth)? },
        "zstack" => WidgetNode::ZStack { children: decode_raw_children(&obj, arena, ctx, depth)? },
        "section" | "card_section" => {
            let child_v = obj.get("child").cloned().ok_or_else(|| "section node requires `child`".to_string())?;
            WidgetNode::CardSection { radius_dip: opt_f32(&obj, "radius").unwrap_or(8.0), padding_dip: opt_f32(&obj, "pad").unwrap_or(8.0), role: opt_role(&obj, "role", SemanticRole::PlatterFill), child: Box::new(decode_raw_value(child_v, arena, ctx, depth + 1)?) }
        }
        other => decode_raw_leaf(&obj, ctx, other)?,
    };
    bind_and_audit_leaf(&mut node, ctx.instance_id, ctx.generation, ctx.logs);
    Ok(KeyedWidgetNode::new(key, node))
}

fn decode_raw_leaf(obj: &Object, ctx: &DecodeCtx<'_>, kind_lower: &str) -> Result<WidgetNode, String> {
    Ok(match kind_lower {
        "spacer" => WidgetNode::Spacer { min_dip: opt_f32(obj, "min").unwrap_or(0.0) },
        "text" => {
            let font = opt_str(obj, "font").and_then(|s| FontRole::from_str_name(&s)).unwrap_or(FontRole::Body);
            let max_lines = if opt_bool(obj, "marquee", false) {
                shell_widget_ir::TEXT_MAX_LINES_MARQUEE
            } else {
                let raw = opt_i64(obj, "max_lines").unwrap_or(1);
                if raw == 0 { shell_widget_ir::TEXT_MAX_LINES_MARQUEE } else { raw.clamp(1, 6) as u8 }
            };
            WidgetNode::Text {
                value: opt_str(obj, "value").unwrap_or_default(), font, size_dip: opt_f32(obj, "size").unwrap_or_else(|| font.default_size_dip()),
                bold: opt_bool(obj, "bold", false), tabular_nums: opt_bool(obj, "tabular", false),
                max_lines, role: opt_role(obj, "role", SemanticRole::Primary),
            }
        }
        "icon" => WidgetNode::Icon { symbol: opt_str(obj, "symbol").and_then(|s| parse_sym(&s, ctx, Some(SfSymbol::Sparkles))).unwrap_or(SfSymbol::Sparkles), size_dip: opt_f32(obj, "size").unwrap_or(16.0), role: opt_role(obj, "role", SemanticRole::Primary) },
        "image" => WidgetNode::Image {
            source: opt_str(obj, "source").unwrap_or_default(), width_dip: opt_f32(obj, "w").unwrap_or(40.0), height_dip: opt_f32(obj, "h").unwrap_or(40.0),
            radius_dip: opt_f32(obj, "radius").unwrap_or(8.0), fallback_icon: opt_str(obj, "fallback").and_then(|s| parse_sym(&s, ctx, Some(SfSymbol::MusicNote))),
        },
        "button" => {
            let label = opt_str(obj, "label").unwrap_or_else(|| "Action".into());
            WidgetNode::Button {
                token: CallbackToken::new(ctx.instance_id, ctx.generation, opt_str(obj, "slot_id").unwrap_or_else(|| label.clone())),
                label, icon: opt_str(obj, "symbol").and_then(|s| SfSymbol::from_name(&s)),
                min_width_dip: opt_f32(obj, "min_w").unwrap_or(28.0), min_height_dip: opt_f32(obj, "min_h").unwrap_or(28.0),
                role: opt_role(obj, "role", SemanticRole::Accent), pill: opt_bool(obj, "pill", true),
            }
        }
        "toggle" => {
            let label = opt_str(obj, "label").unwrap_or_else(|| "Item".into());
            WidgetNode::Toggle { checked: opt_bool(obj, "checked", false), token: CallbackToken::new(ctx.instance_id, ctx.generation, opt_str(obj, "slot_id").unwrap_or_else(|| label.clone())), label }
        }
        "notepad" => WidgetNode::NotePad {
            text: opt_str(obj, "text").unwrap_or_default(), placeholder: opt_str(obj, "placeholder").unwrap_or_default(),
            slot_id: opt_str(obj, "slot_id").unwrap_or_else(|| "save_note".into()), font_size_dip: opt_f32(obj, "font_size").unwrap_or(12.5),
            min_height_dip: opt_f32(obj, "min_h").unwrap_or(72.0), role: opt_role(obj, "role", SemanticRole::Primary),
            title: opt_str(obj, "title").unwrap_or_default(), compact: opt_bool(obj, "compact", false),
            show_copy: opt_bool(obj, "show_copy", false), show_clear: opt_bool(obj, "show_clear", false), copied: opt_bool(obj, "copied", false),
            copy_token: opt_bool(obj, "show_copy", false).then(|| CallbackToken::new(ctx.instance_id, ctx.generation, opt_str(obj, "copy_slot").unwrap_or_else(|| "note_copy".into()))),
            clear_token: opt_bool(obj, "show_clear", false).then(|| CallbackToken::new(ctx.instance_id, ctx.generation, opt_str(obj, "clear_slot").unwrap_or_else(|| "note_clear".into()))),
        },
        "ring" | "progress_ring" => WidgetNode::ProgressRing {
            value_01: opt_f32(obj, "value").unwrap_or(0.0), diameter_dip: opt_f32(obj, "diameter").unwrap_or(44.0), stroke_dip: opt_f32(obj, "stroke").unwrap_or(4.5),
            role: opt_role(obj, "role", SemanticRole::Accent), center_label: opt_str(obj, "center_label"), center_icon: opt_str(obj, "center_icon").and_then(|s| SfSymbol::from_name(&s)),
        },
        "gauge" | "linear_gauge" => WidgetNode::LinearGauge { value_01: opt_f32(obj, "value").unwrap_or(0.0), height_dip: opt_f32(obj, "height").unwrap_or(6.0), role: opt_role(obj, "role", SemanticRole::Accent) },
        "sparkline" => WidgetNode::Sparkline { points: read_f32_vec(obj, "points"), height_dip: opt_f32(obj, "height").unwrap_or(44.0), role: opt_role(obj, "role", SemanticRole::Accent), show_area: opt_bool(obj, "show_area", true) },
        "bars" | "bar_chart" => WidgetNode::BarChart { values: read_f32_vec(obj, "values"), labels: read_str_vec(obj, "labels"), height_dip: opt_f32(obj, "height").unwrap_or(48.0), role: opt_role(obj, "role", SemanticRole::Accent) },
        "clock" | "analog_clock" => WidgetNode::AnalogClock {
            hour: opt_i64(obj, "hour").unwrap_or(9).rem_euclid(24) as u8, minute: opt_i64(obj, "minute").unwrap_or(41).rem_euclid(60) as u8,
            second: opt_i64(obj, "second").unwrap_or(0).rem_euclid(60) as u8, diameter_dip: opt_f32(obj, "diameter").unwrap_or(96.0),
            show_seconds: opt_bool(obj, "show_seconds", true), dial_style: opt_str(obj, "dial_style").unwrap_or_else(|| "auto".into()),
            sweep_seconds: opt_bool(obj, "sweep_seconds", true), live: opt_bool(obj, "live", true),
        },
        "calendar_grid" => WidgetNode::CalendarGrid {
            year: opt_i64(obj, "year").unwrap_or(2026).clamp(1970, 2100) as u16, month: opt_i64(obj, "month").unwrap_or(1).clamp(1, 12) as u8,
            today: opt_i64(obj, "today").unwrap_or(1).clamp(0, 31) as u8, first_weekday_sun0: opt_i64(obj, "first_weekday").unwrap_or(0).rem_euclid(7) as u8,
            days_in_month: opt_i64(obj, "days_in_month").unwrap_or(30).clamp(28, 31) as u8, compact: opt_bool(obj, "compact", false),
        },
        "temp_bar" => WidgetNode::TempRangeBar { low_01: opt_f32(obj, "low_01").unwrap_or(0.2).clamp(0.0, 1.0), high_01: opt_f32(obj, "high_01").unwrap_or(0.8).clamp(0.0, 1.0), current_01: opt_f32(obj, "current_01").map(|v| v.clamp(0.0, 1.0)) },
        "badge" => WidgetNode::Badge { text: opt_str(obj, "text").unwrap_or_default(), icon: opt_str(obj, "symbol").and_then(|s| SfSymbol::from_name(&s)), role: opt_role(obj, "role", SemanticRole::Accent) },
        "divider" => WidgetNode::Divider,
        "skeleton" => WidgetNode::Skeleton { width_dip: opt_f32(obj, "width"), height_dip: opt_f32(obj, "height").unwrap_or(14.0), radius_dip: opt_f32(obj, "radius").unwrap_or(6.0) },
        "scrollview" | "scroll" | "textinput" | "input" => return Err(format!("forbidden widget node `{kind_lower}` violates Apple HIG widget rules")),
        other => return Err(format!("unknown widget node kind `{other}`")),
    })
}

fn decode_raw_children(obj: &Object, arena: &mut DslArena, ctx: &mut DecodeCtx<'_>, depth: usize) -> Result<Vec<KeyedWidgetNode>, String> {
    let Some(raw) = obj.get("children") else { return Ok(Vec::new()); };
    let list = raw.borrow_ref::<rune_script::runtime::Vec>().map_err(|_| "node.children must be an array".to_string())?;
    if list.len() > MAX_WIDGET_CHILDREN_PER_CONTAINER { return Err(format!("node.children exceeded maximum {MAX_WIDGET_CHILDREN_PER_CONTAINER} items")); }
    let items: Vec<Value> = list.iter().cloned().collect();
    drop(list);
    items.into_iter().map(|c| decode_raw_value(c, arena, ctx, depth + 1)).collect()
}

fn parse_sym(raw: &str, ctx: &DecodeCtx<'_>, fb: Option<SfSymbol>) -> Option<SfSymbol> {
    if raw.trim().is_empty() { return None; }
    SfSymbol::from_name(raw).or_else(|| { ctx.logs.push_warn("ir", format!("unknown SF symbol `{raw}`")); fb })
}

fn read_rgb(obj: &Object, key: &str) -> Option<[u8; 3]> {
    let v = obj.get(key)?.borrow_ref::<rune_script::runtime::Vec>().ok()?;
    (v.len() == 3).then(|| -> Option<[u8; 3]> {
        Some([v[0].as_integer::<i64>().ok()?.clamp(0, 255) as u8, v[1].as_integer::<i64>().ok()?.clamp(0, 255) as u8, v[2].as_integer::<i64>().ok()?.clamp(0, 255) as u8])
    })?
}

fn read_f32_vec(obj: &Object, key: &str) -> Vec<f32> {
    let Some(list) = obj.get(key).and_then(|v| v.borrow_ref::<rune_script::runtime::Vec>().ok()) else { return Vec::new(); };
    list.iter().take(MAX_WIDGET_CHART_ITEMS).map(|it| {
        it.as_float().ok().and_then(f64_opt_finite).or_else(|| it.as_integer::<i64>().ok().map(|n| n as f32))
            .filter(|n| n.is_finite()).map_or(0.0, |n| n.clamp(-1.0e6, 1.0e6))
    }).collect()
}

fn read_str_vec(obj: &Object, key: &str) -> Vec<String> {
    let Some(list) = obj.get(key).and_then(|v| v.borrow_ref::<rune_script::runtime::Vec>().ok()) else { return Vec::new(); };
    list.iter().take(MAX_WIDGET_CHART_ITEMS)
        .filter_map(|it| it.borrow_ref::<rune_script::alloc::String>().ok().map(|s| s.as_str().chars().take(128).collect()))
        .collect()
}
