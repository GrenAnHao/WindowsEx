use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use rune_script::ToValue;
use rune_script::runtime::{Object, Protocol, Value, VmError, VmResult};
use rune_script::{ContextError, Module};
use shell_widget_ir::{
    CallbackToken, CrossAlign, FontRole, MAX_WIDGET_CHART_ITEMS, MAX_WIDGET_CHILDREN_PER_CONTAINER,
    MAX_WIDGET_IR_DEPTH, MAX_WIDGET_IR_TOTAL_NODES, MAX_WIDGET_STRING_BYTES, SemanticRole,
    SfSymbol, WidgetBackground, WidgetNode, WidgetSize,
};

use crate::host::{HostTelemetrySnapshot, context::rune_str, days_in_month_gregorian, weekday_sun0_gregorian, with_exec_ctx};
use crate::ir_decode::{bind_and_audit_leaf, decode_background_obj, f64_opt_finite};

const NODE_MAGIC: u64 = 0x574E;
const BG_MAGIC: u64 = 0x5742;
const TREE_MAGIC: u64 = 0x5754;
static NEXT_EVAL_TAG: AtomicU16 = AtomicU16::new(1);

#[inline]
fn next_eval_tag() -> u16 {
    loop {
        let t = NEXT_EVAL_TAG.fetch_add(1, Ordering::Relaxed);
        if t != 0 { return t; }
    }
}

#[inline]
pub(crate) fn encode_handle(magic: u64, tag: u16, idx: u32) -> i64 {
    ((magic << 48) | (u64::from(tag) << 32) | u64::from(idx)) as i64
}

#[inline]
fn decode_handle(v: &Value, magic: u64, expected_tag: u16) -> Option<u32> {
    let raw = v.as_integer::<i64>().ok()? as u64;
    ((raw >> 48) == magic && ((raw >> 32) as u16) == expected_tag).then_some(raw as u32)
}

#[inline] pub(crate) fn decode_node_idx(v: &Value, expected_tag: u16) -> Option<u32> { decode_handle(v, NODE_MAGIC, expected_tag) }
#[inline] pub(crate) fn decode_bg_idx(v: &Value, expected_tag: u16) -> Option<u32> { decode_handle(v, BG_MAGIC, expected_tag) }
#[inline] pub(crate) fn is_tree_handle(v: &Value, expected_tag: u16) -> bool { decode_handle(v, TREE_MAGIC, expected_tag).is_some() }

#[derive(Clone, rune_script::Any)]
#[rune(module = rune_script)]
pub(crate) struct ScriptCtx {
    pub size: WidgetSize,
    pub instance_id: i64,
    pub generation: i64,
    pub dev_mode: bool,
    pub telemetry: Arc<HostTelemetrySnapshot>,
}

#[derive(Clone)]
pub(crate) struct DslTreeData {
    pub background: WidgetBackground,
    pub next_refresh_secs: Option<u64>,
    pub smart_relevance_score: f32,
    pub skeleton_loading: bool,
    pub root: DslSlot,
}

#[derive(Clone)]
pub(crate) enum DslSlot { Fast(u32), Raw(Value) }

pub(crate) enum ArenaKind {
    Column { gap_dip: f32, padding_dip: f32, align: CrossAlign, start: u32, len: u16 },
    Row { gap_dip: f32, padding_dip: f32, align: CrossAlign, start: u32, len: u16 },
    ZStack { start: u32, len: u16 },
    Section { radius_dip: f32, padding_dip: f32, role: SemanticRole, child: DslSlot },
    Leaf(Option<WidgetNode>),
}

pub(crate) struct ArenaNode {
    pub key: String,
    pub kind: ArenaKind,
    pub uses: u32,
    pub count: u32,
    pub depth: u16,
}

pub struct DslArena {
    pub(crate) eval_tag: u16,
    pub(crate) nodes: Vec<ArenaNode>,
    pub(crate) children: Vec<DslSlot>,
    pub(crate) bgs: Vec<WidgetBackground>,
    pub(crate) tree: Option<DslTreeData>,
}

impl Default for DslArena {
    fn default() -> Self {
        Self { eval_tag: next_eval_tag(), nodes: Vec::new(), children: Vec::new(), bgs: Vec::new(), tree: None }
    }
}

impl DslArena {
    pub fn with_default_capacity() -> Self {
        Self { eval_tag: next_eval_tag(), nodes: Vec::with_capacity(64), children: Vec::with_capacity(64), bgs: Vec::with_capacity(4), tree: None }
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.children.clear();
        self.bgs.clear();
        self.tree = None;
    }

    pub fn reset_for_eval(&mut self) {
        self.clear();
        self.eval_tag = next_eval_tag();
    }

    #[inline]
    pub(crate) fn push_node(&mut self, key: String, kind: ArenaKind, uses: u32, count: u32, depth: u16) -> i64 {
        let idx = self.nodes.len() as u32;
        self.nodes.push(ArenaNode { key, kind, uses, count, depth });
        encode_handle(NODE_MAGIC, self.eval_tag, idx)
    }

    #[inline]
    pub(crate) fn bg_by_idx(&self, idx: u32) -> WidgetBackground {
        if idx == u32::MAX { WidgetBackground::SystemGlass }
        else { self.bgs.get(idx as usize).cloned().unwrap_or(WidgetBackground::SystemGlass) }
    }
}

pub fn install_ui_dsl_module(ctx: &mut rune_script::Context) -> Result<(), ContextError> {
    let mut m = Module::with_crate("ui")?;
    m.ty::<ScriptCtx>()?;
    m.field_function(&Protocol::GET, "size", |c: &ScriptCtx| c.size.as_str_id())?;
    m.field_function(&Protocol::GET, "width", |c: &ScriptCtx| c.size.dimensions_dip().0 as f64)?;
    m.field_function(&Protocol::GET, "height", |c: &ScriptCtx| c.size.dimensions_dip().1 as f64)?;
    m.field_function(&Protocol::GET, "instance_id", |c: &ScriptCtx| c.instance_id)?;
    m.field_function(&Protocol::GET, "generation", |c: &ScriptCtx| c.generation)?;
    m.field_function(&Protocol::GET, "dev_mode", |c: &ScriptCtx| c.dev_mode)?;
    m.field_function(&Protocol::GET, "locale", |c: &ScriptCtx| rune_str(&c.telemetry.locale))?;
    m.field_function(&Protocol::GET, "dark_mode", |c: &ScriptCtx| c.telemetry.dark_mode)?;
    m.field_function(&Protocol::GET, "reduce_transparency", |c: &ScriptCtx| c.telemetry.reduce_transparency)?;
    m.associated_function("get", script_ctx_get)?;
    register_containers_and_bg(&mut m)?;
    register_leaves(&mut m)?;
    register_composites(&mut m)?;
    register_visuals(&mut m)?;
    ctx.install(m)
}

fn script_ctx_get(c: &ScriptCtx, key: &str) -> VmResult<Option<Value>> {
    let res = match key {
        "size" => c.size.as_str_id().to_value(),
        "width" => (c.size.dimensions_dip().0 as f64).to_value(),
        "height" => (c.size.dimensions_dip().1 as f64).to_value(),
        "instance_id" => c.instance_id.to_value(),
        "generation" => c.generation.to_value(),
        "dev_mode" => c.dev_mode.to_value(),
        "locale" => c.telemetry.locale.as_str().to_value(),
        "dark_mode" => c.telemetry.dark_mode.to_value(),
        "reduce_transparency" => c.telemetry.reduce_transparency.to_value(),
        _ => return VmResult::Ok(None),
    };
    match res { Ok(v) => VmResult::Ok(Some(v)), Err(_) => VmResult::Err(VmError::panic("alloc limit exceeded")) }
}

fn push_bg(bg: WidgetBackground) -> i64 {
    with_exec_ctx(|h| {
        let idx = h.dsl_arena.bgs.len() as u32;
        h.dsl_arena.bgs.push(bg);
        encode_handle(BG_MAGIC, h.dsl_arena.eval_tag, idx)
    }).unwrap_or(0)
}

fn register_containers_and_bg(m: &mut Module) -> Result<(), ContextError> {
    m.function("tree", |bg: Value, r: i64, rel: f64, root: Value| make_tree(bg, r, rel, false, root)).build()?;
    m.function("tree_loading", |bg: Value, r: i64, rel: f64, root: Value| make_tree(bg, r, rel, true, root)).build()?;
    m.function("gradient", |from: &[Value], to: &[Value], angle: f64| -> i64 {
        push_bg(WidgetBackground::Gradient { from_rgb: slice_rgb_vals(from, [36, 98, 210]), to_rgb: slice_rgb_vals(to, [24, 52, 136]), angle_deg: finite_f32_or(angle, 150.0).rem_euclid(360.0) })
    }).build()?;
    m.function("solid_bg", |rgb: &[Value]| -> i64 { push_bg(WidgetBackground::SolidRgb(slice_rgb_vals(rgb, [32, 34, 42]))) }).build()?;
    m.function("glass_bg", || -> i64 { with_exec_ctx(|h| encode_handle(BG_MAGIC, h.dsl_arena.eval_tag, u32::MAX)).unwrap_or(0) }).build()?;
    m.function("photo_bg", |id: &str, a: f64| -> i64 {
        push_bg(WidgetBackground::PhotoPalette { theme_id: clip_str(id, 256), scrim_alpha: finite_f32_or(a, 0.32).clamp(0.0, 0.85) })
    }).build()?;
    m.function("local_photo_bg", |p: &str, fb: &str, a: f64| -> i64 {
        push_bg(WidgetBackground::LocalPhoto { path: clip_str(p, MAX_WIDGET_STRING_BYTES), fallback_theme_id: clip_str(fb, 256), scrim_alpha: finite_f32_or(a, 0.42).clamp(0.0, 0.85) })
    }).build()?;
    m.function("col", |k: &str, g: f64, p: f64, a: &str, c: &[Value]| make_flex(k, g, p, a, c, true)).build()?;
    m.function("row", |k: &str, g: f64, p: f64, a: &str, c: &[Value]| make_flex(k, g, p, a, c, false)).build()?;
    m.function("zstack", |k: &str, c: &[Value]| -> VmResult<i64> { make_multi(k, c, |start, len| ArenaKind::ZStack { start, len }) }).build()?;
    m.function("section", |k: &str, r: f64, p: f64, role: &str, child: Value| -> VmResult<i64> {
        let res = with_exec_ctx(|h| -> Result<i64, VmError> {
            let (cnt, cd) = check_slot(&child, &h.dsl_arena)?;
            let (total, depth) = (1 + cnt, 1 + cd);
            if depth > MAX_WIDGET_IR_DEPTH { return Err(VmError::panic(format!("invalid_ir: widget node tree exceeded maximum nesting depth ({MAX_WIDGET_IR_DEPTH})"))); }
            if total > MAX_WIDGET_IR_TOTAL_NODES { return Err(VmError::panic(format!("invalid_ir: widget node tree exceeded maximum total node budget ({MAX_WIDGET_IR_TOTAL_NODES})"))); }
            let slot = push_slot(&mut h.dsl_arena, &child);
            Ok(h.dsl_arena.push_node(clip_str(k, 256), ArenaKind::Section {
                radius_dip: finite_f32_or(r, 8.0).clamp(2.0, 18.0), padding_dip: finite_f32_or(p, 8.0).clamp(2.0, 24.0),
                role: role_or(role, SemanticRole::PlatterFill), child: slot,
            }, 0, total as u32, depth as u16))
        }).unwrap_or_else(|| Err(VmError::panic("ui::section called outside sandbox")));
        match res { Ok(v) => VmResult::Ok(v), Err(e) => VmResult::Err(e) }
    }).build()?;
    m.function("spacer", |k: &str, min_dip: f64| -> i64 { leaf_plain(k, WidgetNode::Spacer { min_dip: finite_f32_or(min_dip, 0.0).clamp(0.0, 1024.0) }) }).build()?;
    Ok(())
}

fn register_leaves(m: &mut Module) -> Result<(), ContextError> {
    m.function("text", |k: &str, val: &str, font: &str, sz: f64, ex: Value| -> i64 {
        let font_role = FontRole::from_str_name(font).unwrap_or(FontRole::Body);
        let (mut role, mut bold, mut tabular_nums, mut max_lines) = (SemanticRole::Primary, false, false, 1u8);
        if let Ok(r) = ex.borrow_ref::<rune_script::alloc::String>() {
            let (r_part, flags) = r.as_str().split_once('|').unwrap_or((r.as_str(), ""));
            role = role_or(r_part, role);
            for b in flags.bytes() {
                match b {
                    b'b' => bold = true,
                    b't' => tabular_nums = true,
                    b'm' => max_lines = shell_widget_ir::TEXT_MAX_LINES_MARQUEE,
                    b'2'..=b'6' => max_lines = b - b'0',
                    _ => {}
                }
            }
        } else if let Ok(o) = ex.borrow_ref::<Object>() {
            role = opt_role(&o, "role", role); bold = opt_bool(&o, "bold", false);
            tabular_nums = opt_bool(&o, "tabular", false);
            max_lines = if opt_bool(&o, "marquee", false) {
                shell_widget_ir::TEXT_MAX_LINES_MARQUEE
            } else {
                let raw = opt_i64(&o, "max_lines").unwrap_or(1);
                if raw == 0 { shell_widget_ir::TEXT_MAX_LINES_MARQUEE } else { raw.clamp(1, 6) as u8 }
            };
        }
        leaf_audited(k, WidgetNode::Text { value: clip_str(val, MAX_WIDGET_STRING_BYTES), font: font_role, size_dip: f64_opt_finite(sz).unwrap_or_else(|| font_role.default_size_dip()), bold, tabular_nums, max_lines, role })
    }).build()?;
    m.function("icon", |k: &str, sym: &str, sz: f64, role: &str| -> i64 {
        leaf_plain(k, WidgetNode::Icon { symbol: sym_or_warn(sym, Some(SfSymbol::Sparkles)).unwrap_or(SfSymbol::Sparkles), size_dip: finite_f32_or(sz, 16.0).clamp(10.0, 64.0), role: role_or(role, SemanticRole::Primary) })
    }).build()?;
    m.function("image", |k: &str, src: &str, w: f64, h: f64, ex: Value| -> i64 {
        let (mut fb, mut radius_dip) = (None, 8.0_f32);
        if let Ok(s) = ex.borrow_ref::<rune_script::alloc::String>() {
            let (fb_s, r_s) = s.as_str().split_once('|').unwrap_or((s.as_str(), ""));
            fb = sym_or_warn(fb_s, Some(SfSymbol::MusicNote));
            if let Ok(r) = r_s.parse::<f32>() && r.is_finite() { radius_dip = r.clamp(0.0, 48.0); }
        } else if let Ok(o) = ex.borrow_ref::<Object>() {
            fb = opt_str(&o, "fallback").and_then(|s| sym_or_warn(&s, Some(SfSymbol::MusicNote)));
            radius_dip = opt_f32(&o, "radius").unwrap_or(8.0).clamp(0.0, 48.0);
        }
        leaf_plain(k, WidgetNode::Image { source: clip_str(src, 512), width_dip: finite_f32_or(w, 40.0).clamp(16.0, 256.0), height_dip: finite_f32_or(h, 40.0).clamp(16.0, 256.0), radius_dip, fallback_icon: fb })
    }).build()?;
    m.function("button", |k: &str, lbl: &str, slot: &str, role: &str, ex: Value| -> i64 {
        let (mut sem, mut icon, mut pill, mut min_width_dip, mut min_height_dip) = (role_or(role, SemanticRole::Accent), None, true, 28.0_f32, 28.0_f32);
        if let Ok(s) = ex.borrow_ref::<rune_script::alloc::String>() {
            let mut parts = s.as_str().split('|');
            if let Some(sym_s) = parts.next().filter(|p| !p.is_empty()) { icon = SfSymbol::from_name(sym_s); }
            if let Some(w_s) = parts.next().filter(|p| !p.is_empty()) && let Ok(w) = w_s.parse::<f32>() && w.is_finite() { min_width_dip = w; }
            if let Some(h_s) = parts.next().filter(|p| !p.is_empty()) && let Ok(h) = h_s.parse::<f32>() && h.is_finite() { min_height_dip = h; }
            if let Some(flags) = parts.next() && flags.contains('r') { pill = false; }
        } else if let Ok(o) = ex.borrow_ref::<Object>() {
            sem = opt_role(&o, "role", sem); icon = opt_str(&o, "symbol").and_then(|s| SfSymbol::from_name(&s));
            pill = opt_bool(&o, "pill", true); min_width_dip = opt_f32(&o, "min_w").unwrap_or(28.0); min_height_dip = opt_f32(&o, "min_h").unwrap_or(28.0);
        }
        leaf_audited(k, WidgetNode::Button { label: clip_str(lbl, MAX_WIDGET_STRING_BYTES), icon, token: CallbackToken::new(0, 0, clip_str(slot, 256)), min_width_dip, min_height_dip, role: sem, pill })
    }).build()?;
    m.function("toggle", |k: &str, lbl: &str, checked: bool, slot: &str| -> i64 {
        leaf_audited(k, WidgetNode::Toggle { label: clip_str(lbl, MAX_WIDGET_STRING_BYTES), checked, token: CallbackToken::new(0, 0, clip_str(slot, 256)) })
    }).build()?;
    m.function("notepad", |k: &str, txt: &str, ph: &str, slot: &str, ex: Value| -> i64 {
        let (mut fsz, mut mh, mut role, mut title) = (12.5_f32, 72.0_f32, SemanticRole::Primary, String::new());
        let (mut compact, mut show_copy, mut show_clear, mut copied) = (false, false, false, false);
        let (mut copy_slot, mut clear_slot) = (None, None);
        if let Ok(o) = ex.borrow_ref::<Object>() {
            fsz = opt_f32(&o, "font_size").unwrap_or(12.5); mh = opt_f32(&o, "min_h").unwrap_or(72.0).clamp(36.0, 280.0);
            role = opt_role(&o, "role", role); title = opt_str(&o, "title").unwrap_or_default();
            compact = opt_bool(&o, "compact", false); show_copy = opt_bool(&o, "show_copy", false);
            show_clear = opt_bool(&o, "show_clear", false); copied = opt_bool(&o, "copied", false);
            copy_slot = opt_str(&o, "copy_slot"); clear_slot = opt_str(&o, "clear_slot");
        }
        leaf_audited(k, WidgetNode::NotePad {
            text: clip_str(txt, MAX_WIDGET_STRING_BYTES), placeholder: clip_str(ph, 256), slot_id: clip_str(slot, 128),
            font_size_dip: fsz, min_height_dip: mh, role, title: clip_str(&title, 128), compact, show_copy, show_clear, copied,
            copy_token: show_copy.then(|| CallbackToken::new(0, 0, clip_str(copy_slot.as_deref().unwrap_or("note_copy"), 256))),
            clear_token: show_clear.then(|| CallbackToken::new(0, 0, clip_str(clear_slot.as_deref().unwrap_or("note_clear"), 256))),
        })
    }).build()?;
    m.function("badge", |k: &str, t: &str, sym: Option<String>, role: &str| -> i64 {
        leaf_audited(k, WidgetNode::Badge { text: clip_str(t, MAX_WIDGET_STRING_BYTES), icon: sym.as_deref().and_then(SfSymbol::from_name), role: role_or(role, SemanticRole::Accent) })
    }).build()?;
    m.function("divider", |k: &str| -> i64 { leaf_plain(k, WidgetNode::Divider) }).build()?;
    m.function("skeleton", |k: &str, w: Option<f64>, h: f64, r: f64| -> i64 {
        leaf_plain(k, WidgetNode::Skeleton { width_dip: w.and_then(f64_opt_finite).map(|x| x.clamp(12.0, 1024.0)), height_dip: finite_f32_or(h, 14.0).clamp(8.0, 120.0), radius_dip: finite_f32_or(r, 6.0).clamp(2.0, 20.0) })
    }).build()?;
    Ok(())
}

#[inline]
fn suffix_key(key: &str, suf: &str) -> String {
    let mut out = String::with_capacity(key.len() + suf.len());
    out.push_str(key);
    out.push_str(suf);
    out
}

fn register_composites(m: &mut Module) -> Result<(), ContextError> {
    m.function("header", |key: &str, icon_sym: &str, title: &str, trailing: Value, role: &str| -> VmResult<i64> {
        let ico_node = WidgetNode::Icon { symbol: sym_or_warn(icon_sym, Some(SfSymbol::Sparkles)).unwrap_or(SfSymbol::Sparkles), size_dip: 14.0, role: role_or(role, SemanticRole::Accent) };
        let mut txt_node = WidgetNode::Text { value: clip_str(title, MAX_WIDGET_STRING_BYTES), font: FontRole::Headline, size_dip: 13.0, bold: true, tabular_nums: false, max_lines: 1, role: SemanticRole::Primary };
        let res = with_exec_ctx(|h| -> Result<i64, VmError> {
            let trail_node = decode_node_idx(&trailing, h.dsl_arena.eval_tag);
            let has_trail = trail_node.is_some() || trailing.borrow_ref::<Object>().is_ok();
            let (mut count, mut depth) = (3usize, 1usize);
            if has_trail {
                let (tc, td) = check_slot(&trailing, &h.dsl_arena)?;
                count += 1 + tc; depth = depth.max(1 + td);
                if depth > MAX_WIDGET_IR_DEPTH { return Err(VmError::panic(format!("invalid_ir: widget node tree exceeded maximum nesting depth ({MAX_WIDGET_IR_DEPTH})"))); }
                if count > MAX_WIDGET_IR_TOTAL_NODES { return Err(VmError::panic(format!("invalid_ir: widget node tree exceeded maximum total node budget ({MAX_WIDGET_IR_TOTAL_NODES})"))); }
            }
            bind_and_audit_leaf(&mut txt_node, h.instance_id, h.generation, &h.logs);
            h.dsl_arena.push_node(suffix_key(key, "_i"), ArenaKind::Leaf(Some(ico_node)), 1, 1, 0);
            let i0 = (h.dsl_arena.nodes.len() - 1) as u32;
            h.dsl_arena.push_node(suffix_key(key, "_t"), ArenaKind::Leaf(Some(txt_node)), 1, 1, 0);
            let i1 = (h.dsl_arena.nodes.len() - 1) as u32;
            let trail_slot = has_trail.then(|| push_slot(&mut h.dsl_arena, &trailing));
            let i_sp = trail_slot.is_some().then(|| {
                h.dsl_arena.push_node(suffix_key(key, "_sp"), ArenaKind::Leaf(Some(WidgetNode::Spacer { min_dip: 4.0 })), 1, 1, 0);
                (h.dsl_arena.nodes.len() - 1) as u32
            });
            let start = h.dsl_arena.children.len() as u32;
            h.dsl_arena.children.push(DslSlot::Fast(i0));
            h.dsl_arena.children.push(DslSlot::Fast(i1));
            let len = if let (Some(isp), Some(ts)) = (i_sp, trail_slot) {
                h.dsl_arena.children.push(DslSlot::Fast(isp));
                h.dsl_arena.children.push(ts);
                4u16
            } else { 2u16 };
            Ok(h.dsl_arena.push_node(clip_str(key, 256), ArenaKind::Row { gap_dip: 6.0, padding_dip: 0.0, align: CrossAlign::Center, start, len }, 0, count as u32, depth as u16))
        }).unwrap_or_else(|| Err(VmError::panic("ui::header called outside sandbox")));
        match res { Ok(v) => VmResult::Ok(v), Err(e) => VmResult::Err(e) }
    }).build()?;
    m.function("metric_row", |key: &str, label: &str, value: &str, role: &str| -> i64 {
        let mut l_node = WidgetNode::Text { value: clip_str(label, MAX_WIDGET_STRING_BYTES), font: FontRole::Caption, size_dip: 11.5, bold: false, tabular_nums: false, max_lines: 1, role: SemanticRole::Secondary };
        let mut v_node = WidgetNode::Text { value: clip_str(value, MAX_WIDGET_STRING_BYTES), font: FontRole::Body, size_dip: 13.0, bold: true, tabular_nums: true, max_lines: 1, role: role_or(role, SemanticRole::Primary) };
        with_exec_ctx(|h| {
            bind_and_audit_leaf(&mut l_node, h.instance_id, h.generation, &h.logs);
            bind_and_audit_leaf(&mut v_node, h.instance_id, h.generation, &h.logs);
            h.dsl_arena.push_node(suffix_key(key, "_l"), ArenaKind::Leaf(Some(l_node)), 1, 1, 0);
            let i0 = (h.dsl_arena.nodes.len() - 1) as u32;
            h.dsl_arena.push_node(suffix_key(key, "_sp"), ArenaKind::Leaf(Some(WidgetNode::Spacer { min_dip: 4.0 })), 1, 1, 0);
            let i1 = (h.dsl_arena.nodes.len() - 1) as u32;
            h.dsl_arena.push_node(suffix_key(key, "_v"), ArenaKind::Leaf(Some(v_node)), 1, 1, 0);
            let i2 = (h.dsl_arena.nodes.len() - 1) as u32;
            let start = h.dsl_arena.children.len() as u32;
            h.dsl_arena.children.extend_from_slice(&[DslSlot::Fast(i0), DslSlot::Fast(i1), DslSlot::Fast(i2)]);
            h.dsl_arena.push_node(clip_str(key, 256), ArenaKind::Row { gap_dip: 6.0, padding_dip: 0.0, align: CrossAlign::Center, start, len: 3 }, 0, 4, 1)
        }).unwrap_or(0)
    }).build()?;
    m.function("acc_ring_node", |key: &str, v: f64, sym: &str, role: &str| -> i64 {
        leaf_plain(key, WidgetNode::ProgressRing { value_01: finite_f32_or(v, 0.0).clamp(0.0, 1.0), diameter_dip: 44.0, stroke_dip: 4.5, role: role_or(role, SemanticRole::Accent), center_label: None, center_icon: sym_or_warn(sym, Some(SfSymbol::Sparkles)) })
    }).build()?;
    m.function("acc_inline_node", |key: &str, sym: &str, text: &str, role: &str| -> i64 {
        let i_node = WidgetNode::Icon { symbol: sym_or_warn(sym, Some(SfSymbol::Sparkles)).unwrap_or(SfSymbol::Sparkles), size_dip: 12.0, role: role_or(role, SemanticRole::Accent) };
        let mut t_node = WidgetNode::Text { value: clip_str(text, MAX_WIDGET_STRING_BYTES), font: FontRole::Caption, size_dip: 12.0, bold: true, tabular_nums: true, max_lines: 1, role: SemanticRole::Primary };
        with_exec_ctx(|h| {
            bind_and_audit_leaf(&mut t_node, h.instance_id, h.generation, &h.logs);
            h.dsl_arena.push_node(suffix_key(key, "_i"), ArenaKind::Leaf(Some(i_node)), 1, 1, 0);
            let i0 = (h.dsl_arena.nodes.len() - 1) as u32;
            h.dsl_arena.push_node(suffix_key(key, "_t"), ArenaKind::Leaf(Some(t_node)), 1, 1, 0);
            let i1 = (h.dsl_arena.nodes.len() - 1) as u32;
            let start = h.dsl_arena.children.len() as u32;
            h.dsl_arena.children.extend_from_slice(&[DslSlot::Fast(i0), DslSlot::Fast(i1)]);
            h.dsl_arena.push_node(clip_str(key, 256), ArenaKind::Row { gap_dip: 4.0, padding_dip: 0.0, align: CrossAlign::Center, start, len: 2 }, 0, 3, 1)
        }).unwrap_or(0)
    }).build()?;
    Ok(())
}

fn register_visuals(m: &mut Module) -> Result<(), ContextError> {
    m.function("ring", |k: &str, v: f64, d: f64, role: &str, ex: Value| -> i64 {
        let (mut stroke, mut lbl, mut ico) = (4.5_f32, None, None);
        if let Ok(s) = ex.borrow_ref::<rune_script::alloc::String>() {
            let s = s.as_str();
            if let Some((st_s, rest)) = s.split_once('|') {
                if let Ok(sw) = st_s.parse::<f32>() && sw.is_finite() { stroke = sw.clamp(2.0, 12.0); }
                let (ico_s, lbl_s) = rest.split_once('|').unwrap_or((rest, ""));
                if !ico_s.is_empty() { ico = SfSymbol::from_name(ico_s); }
                if !lbl_s.is_empty() { lbl = Some(clip_str(lbl_s, MAX_WIDGET_STRING_BYTES)); }
            } else { ico = SfSymbol::from_name(s); }
        } else if let Ok(o) = ex.borrow_ref::<Object>() {
            stroke = opt_f32(&o, "stroke").unwrap_or(4.5).clamp(2.0, 12.0);
            lbl = opt_str(&o, "center_label"); ico = opt_str(&o, "center_icon").and_then(|s| SfSymbol::from_name(&s));
        }
        leaf_plain(k, WidgetNode::ProgressRing { value_01: finite_f32_or(v, 0.0).clamp(0.0, 1.0), diameter_dip: finite_f32_or(d, 44.0).clamp(20.0, 120.0), stroke_dip: stroke, role: role_or(role, SemanticRole::Accent), center_label: lbl, center_icon: ico })
    }).build()?;
    m.function("gauge", |k: &str, v: f64, h: f64, role: &str| -> i64 {
        leaf_plain(k, WidgetNode::LinearGauge { value_01: finite_f32_or(v, 0.0).clamp(0.0, 1.0), height_dip: finite_f32_or(h, 6.0).clamp(3.0, 16.0), role: role_or(role, SemanticRole::Accent) })
    }).build()?;
    m.function("sparkline", |k: &str, pts: &[Value], h: f64, role: &str, show_area: bool| -> i64 {
        leaf_plain(k, WidgetNode::Sparkline { points: pts.iter().take(MAX_WIDGET_CHART_ITEMS).map(norm_chart_val).collect(), height_dip: finite_f32_or(h, 44.0).clamp(16.0, 160.0), role: role_or(role, SemanticRole::Accent), show_area })
    }).build()?;
    m.function("bars", |k: &str, vals: &[Value], lbls: &[Value], h: f64, role: &str| -> i64 {
        leaf_plain(k, WidgetNode::BarChart {
            values: vals.iter().take(MAX_WIDGET_CHART_ITEMS).map(norm_chart_val).collect(),
            labels: lbls.iter().take(MAX_WIDGET_CHART_ITEMS).filter_map(|v| v.borrow_ref::<rune_script::alloc::String>().ok().map(|s| clip_str(s.as_str(), 256))).collect(),
            height_dip: finite_f32_or(h, 48.0).clamp(18.0, 160.0), role: role_or(role, SemanticRole::Accent),
        })
    }).build()?;
    m.function("clock", |k: &str, hour: i64, minute: i64, second: i64, opts: Value| -> i64 {
        let (mut diam, mut show_sec, mut style, mut sweep, mut live) = (96.0_f32, true, "auto".to_string(), true, true);
        if let Ok(d) = opts.as_float() { if d.is_finite() { diam = (d as f32).clamp(36.0, 260.0); } }
        else if let Ok(di) = opts.as_integer::<i64>() { diam = (di as f32).clamp(36.0, 260.0); }
        else if let Ok(o) = opts.borrow_ref::<Object>() {
            diam = opt_f32(&o, "diameter").unwrap_or(96.0).clamp(36.0, 260.0);
            show_sec = opt_bool(&o, "show_seconds", true); style = opt_str(&o, "dial_style").unwrap_or_else(|| "auto".into());
            sweep = opt_bool(&o, "sweep_seconds", true); live = opt_bool(&o, "live", true);
        }
        leaf_plain(k, WidgetNode::AnalogClock { hour: hour.rem_euclid(24) as u8, minute: minute.rem_euclid(60) as u8, second: second.rem_euclid(60) as u8, diameter_dip: diam, show_seconds: show_sec, dial_style: clip_str(&style, 64), sweep_seconds: sweep, live })
    }).build()?;
    m.function("calendar_grid", |k: &str, yr: i64, mo: i64, today: i64, compact: bool| -> i64 {
        let (y, m) = (yr.clamp(1970, 2100) as i32, mo.clamp(1, 12) as u8);
        let dim = days_in_month_gregorian(y, m);
        leaf_plain(k, WidgetNode::CalendarGrid { year: y as u16, month: m, today: today.clamp(0, i64::from(dim)) as u8, first_weekday_sun0: weekday_sun0_gregorian(y, m, 1), days_in_month: dim, compact })
    }).build()?;
    m.function("temp_bar", |k: &str, lo: f64, hi: f64, cur: f64| -> i64 {
        let (mut low_01, mut high_01) = (if lo.is_finite() { (lo as f32).clamp(0.0, 1.0) } else { 0.2 }, if hi.is_finite() { (hi as f32).clamp(0.0, 1.0) } else { 0.8 });
        if low_01 > high_01 { std::mem::swap(&mut low_01, &mut high_01); }
        leaf_plain(k, WidgetNode::TempRangeBar { low_01, high_01, current_01: (0.0..=1.0).contains(&cur).then_some(cur as f32) })
    }).build()?;
    Ok(())
}

fn make_tree(bg: Value, next_refresh_secs: i64, relevance: f64, skeleton: bool, root: Value) -> VmResult<i64> {
    let res = with_exec_ctx(|h| -> Result<i64, VmError> {
        let tag = h.dsl_arena.eval_tag;
        let background = if let Some(bi) = decode_bg_idx(&bg, tag) { h.dsl_arena.bg_by_idx(bi) }
            else if let Ok(o) = bg.borrow_ref::<Object>() { decode_background_obj(&o) } else { WidgetBackground::SystemGlass };
        let slot = if let Some(idx) = decode_node_idx(&root, tag) { DslSlot::Fast(idx) }
            else if root.borrow_ref::<Object>().is_ok() { DslSlot::Raw(root) }
            else { return Err(VmError::panic("invalid_ir: each widget node must be an Object")); };
        let score = if relevance.is_finite() { (relevance as f32).clamp(0.0, 1.0) } else { 0.5 };
        h.dsl_arena.tree = Some(DslTreeData { background, next_refresh_secs: Some(next_refresh_secs.clamp(1, 86_400) as u64), smart_relevance_score: score, skeleton_loading: skeleton, root: slot });
        Ok(encode_handle(TREE_MAGIC, tag, 0))
    }).unwrap_or_else(|| Err(VmError::panic("ui::tree called outside sandbox")));
    match res { Ok(v) => VmResult::Ok(v), Err(e) => VmResult::Err(e) }
}

fn make_flex(key: &str, gap: f64, pad: f64, align: &str, children: &[Value], is_col: bool) -> VmResult<i64> {
    let (gap_dip, padding_dip, align) = (finite_f32_or(gap, 6.0).clamp(0.0, 256.0), finite_f32_or(pad, 0.0).clamp(0.0, 256.0), CrossAlign::from_str_name(align).unwrap_or(CrossAlign::Start));
    make_multi(key, children, |start, len| if is_col { ArenaKind::Column { gap_dip, padding_dip, align, start, len } } else { ArenaKind::Row { gap_dip, padding_dip, align, start, len } })
}

fn check_slot(v: &Value, arena: &DslArena) -> Result<(usize, usize), VmError> {
    if let Some(idx) = decode_node_idx(v, arena.eval_tag) {
        let n = arena.nodes.get(idx as usize).ok_or_else(|| VmError::panic("invalid_ir: unknown node handle"))?;
        Ok((n.count as usize, n.depth as usize))
    } else if v.borrow_ref::<Object>().is_ok() { Ok((1, 0)) }
    else { Err(VmError::panic("invalid_ir: each widget node must be an Object")) }
}

#[inline]
fn push_slot(arena: &mut DslArena, v: &Value) -> DslSlot {
    if let Some(idx) = decode_node_idx(v, arena.eval_tag) {
        if let Some(an) = arena.nodes.get_mut(idx as usize) { an.uses = an.uses.saturating_add(1); }
        DslSlot::Fast(idx)
    } else { DslSlot::Raw(v.clone()) }
}

fn make_multi(key: &str, children: &[Value], build_kind: impl FnOnce(u32, u16) -> ArenaKind) -> VmResult<i64> {
    if children.len() > MAX_WIDGET_CHILDREN_PER_CONTAINER {
        return VmResult::Err(VmError::panic(format!("invalid_ir: node.children exceeded maximum {MAX_WIDGET_CHILDREN_PER_CONTAINER} items")));
    }
    let res = with_exec_ctx(|h| -> Result<i64, VmError> {
        let (mut total, mut max_d) = (1usize, 0usize);
        for c in children {
            let (cnt, d) = check_slot(c, &h.dsl_arena)?;
            total = total.saturating_add(cnt); max_d = max_d.max(d + 1);
        }
        if max_d > MAX_WIDGET_IR_DEPTH { return Err(VmError::panic(format!("invalid_ir: widget node tree exceeded maximum nesting depth ({MAX_WIDGET_IR_DEPTH})"))); }
        if total > MAX_WIDGET_IR_TOTAL_NODES { return Err(VmError::panic(format!("invalid_ir: widget node tree exceeded maximum total node budget ({MAX_WIDGET_IR_TOTAL_NODES})"))); }
        let start = h.dsl_arena.children.len() as u32;
        for c in children {
            let s = push_slot(&mut h.dsl_arena, c);
            h.dsl_arena.children.push(s);
        }
        Ok(h.dsl_arena.push_node(clip_str(key, 256), build_kind(start, children.len() as u16), 0, total as u32, max_d as u16))
    }).unwrap_or_else(|| Err(VmError::panic("ui container called outside sandbox")));
    match res { Ok(v) => VmResult::Ok(v), Err(e) => VmResult::Err(e) }
}

#[inline]
fn leaf_plain(key: &str, node: WidgetNode) -> i64 {
    with_exec_ctx(|h| h.dsl_arena.push_node(clip_str(key, 256), ArenaKind::Leaf(Some(node)), 0, 1, 0)).unwrap_or(0)
}

#[inline]
fn leaf_audited(key: &str, mut node: WidgetNode) -> i64 {
    with_exec_ctx(|h| {
        bind_and_audit_leaf(&mut node, h.instance_id, h.generation, &h.logs);
        h.dsl_arena.push_node(clip_str(key, 256), ArenaKind::Leaf(Some(node)), 0, 1, 0)
    }).unwrap_or(0)
}

#[inline] fn finite_f32_or(v: f64, def: f32) -> f32 { f64_opt_finite(v).unwrap_or(def) }
#[inline] fn norm_chart_val(val: &Value) -> f32 {
    if let Ok(v) = val.as_float() && v.is_finite() { let f = v as f32; if f.is_finite() { return f.clamp(-1.0e6, 1.0e6); } }
    if let Ok(i) = val.as_integer::<i64>() { return (i as f32).clamp(-1.0e6, 1.0e6); }
    0.0
}
#[inline] fn role_or(s: &str, def: SemanticRole) -> SemanticRole { SemanticRole::from_str_name(s).unwrap_or(def) }

pub(crate) fn clip_str(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes { return s.to_string(); }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) { end -= 1; }
    s[..end].to_string()
}

pub(crate) fn sym_or_warn(raw: &str, fb: Option<SfSymbol>) -> Option<SfSymbol> {
    if raw.trim().is_empty() { return None; }
    if let Some(sym) = SfSymbol::from_name(raw) { return Some(sym); }
    with_exec_ctx(|h| h.logs.push_warn("ir", format!("unknown SF symbol `{raw}`")));
    fb
}

pub(crate) fn slice_rgb_vals(v: &[Value], def: [u8; 3]) -> [u8; 3] {
    if v.len() == 3 && let (Ok(r), Ok(g), Ok(b)) = (v[0].as_integer::<i64>(), v[1].as_integer::<i64>(), v[2].as_integer::<i64>()) {
        [r.clamp(0, 255) as u8, g.clamp(0, 255) as u8, b.clamp(0, 255) as u8]
    } else { def }
}
pub(crate) fn opt_str(o: &Object, k: &str) -> Option<String> { o.get(k)?.borrow_ref::<rune_script::alloc::String>().ok().map(|s| clip_str(s.as_str(), MAX_WIDGET_STRING_BYTES)) }
pub(crate) fn opt_bool(o: &Object, k: &str, def: bool) -> bool { o.get(k).and_then(|v| v.as_bool().ok()).unwrap_or(def) }
pub(crate) fn opt_i64(o: &Object, k: &str) -> Option<i64> { o.get(k)?.as_integer().ok() }
pub(crate) fn opt_f32(o: &Object, k: &str) -> Option<f32> {
    let v = o.get(k)?;
    v.as_float().ok().and_then(f64_opt_finite).or_else(|| v.as_integer::<i64>().ok().map(|n| n as f32).filter(|n| n.is_finite()))
}
pub(crate) fn opt_role(o: &Object, k: &str, def: SemanticRole) -> SemanticRole { opt_str(o, k).and_then(|s| SemanticRole::from_str_name(&s)).unwrap_or(def) }
