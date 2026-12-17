//! Interactive widget buttons, toggles, and inline editable Quick Scratchpad renderer.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::{Anim, Color, Cursor, El, InputBudget, Key, KeyEvent, Spring, TextEdit, TextStyle, Tx, TxHandler, col, el, icon, row, text, text_input};
use shell_widget_ir::{CallbackToken, KeyedWidgetNode, MAX_WIDGET_STRING_BYTES, SemanticRole, SfSymbol, WidgetNode, WidgetRenderMode};

use crate::colors::{NotesHeaderColors, widget_button_interaction_colors, widget_calendar_colors, widget_notes_header_colors, widget_toggle_interaction_colors};
use crate::i18n::UiLocale;
use crate::motion::{SPRING_GLASS_PRESS_DOWN, SPRING_GLASS_PRESS_RELEASE};

use super::DesktopWidgetsState;
use super::mode_color::resolve_role_color;
use super::primitives::PrimitiveCtx;
use super::symbols::icon_for_sf_symbol;

pub type WidgetNoteTextChangeCallback = Arc<dyn Fn(u64, String, String) + Send + Sync>;

pub(super) struct ButtonSpec<'a> {
    pub label: &'a str, pub sym: Option<SfSymbol>, pub token: CallbackToken,
    pub min_width_dip: f32, pub min_height_dip: f32, pub role: SemanticRole, pub pill: bool,
}

fn press_anims(reduce: bool) -> (Anim, Anim) {
    if reduce { (Spring::NONE.into(), Spring::NONE.into()) } else { (SPRING_GLASS_PRESS_DOWN.into(), SPRING_GLASS_PRESS_RELEASE.into()) }
}

pub(super) fn render_button(key: &str, spec: ButtonSpec<'_>, ctx: &PrimitiveCtx<'_>) -> El {
    let (bg, fg) = (resolve_role_color(ctx.palette, SemanticRole::PlatterFill, ctx.dark), resolve_role_color(ctx.palette, spec.role, ctx.dark));
    let accent = matches!(spec.role, SemanticRole::Accent | SemanticRole::Warning | SemanticRole::Positive | SemanticRole::Critical).then_some(fg);
    let (rb, hf, pf, hb, pb) = widget_button_interaction_colors(ctx.dark, ctx.palette.dark_text_polarity, accent);
    let (da, ua) = press_anims(ctx.reduce_motion);
    let is_circle = spec.label.is_empty() && spec.pill;
    let radius = if is_circle { spec.min_width_dip.max(spec.min_height_dip).max(28.0) * 0.5 } else if spec.pill { (spec.min_height_dip * 0.5).max(12.0) } else { 8.0 };
    let (cb, token) = (ctx.on_action.clone(), spec.token);
    let lbl = if spec.label.is_empty() { spec.sym.map_or("Button", |s| s.as_name()).to_string() } else { spec.label.to_string() };
    let mut btn = row().key(key).role("button").label(lbl).center().radius(radius).continuous_corners()
        .fill(bg).border(1.0, rb).hover_fill(hf).press_fill(pf).hover_border(hb).press_border(pb)
        .cursor(Cursor::Pointer).hover_scale(if ctx.reduce_motion { 1.0 } else { 1.03 }).press_scale(if ctx.reduce_motion { 1.0 } else { 0.95 })
        .press_motion(da, ua).hit().on_press(TxHandler::any(move |_| { if let Some(h) = &cb { h(token.clone()); } }));
    btn = if is_circle { let d = spec.min_width_dip.max(spec.min_height_dip).max(28.0); btn.size(d, d) }
          else { btn.min_w(spec.min_width_dip.max(1.0)).min_h(spec.min_height_dip.max(1.0)).px(9.0).gap(4.0) };
    if let Some(s) = spec.sym { btn = btn.child(icon(icon_for_sf_symbol(s), 13.0).key(format!("{key}-ico")).color(fg)); }
    if !spec.label.is_empty() { btn = btn.child(text(spec.label.to_string()).key(format!("{key}-lbl")).font(TextStyle::new(11.5, 600.0)).color(fg).truncate()); }
    btn
}

pub(super) fn render_toggle(key: &str, label: &str, checked: bool, token: CallbackToken, ctx: &PrimitiveCtx<'_>) -> El {
    let (pri, sec) = (resolve_role_color(ctx.palette, SemanticRole::Primary, ctx.dark), resolve_role_color(ctx.palette, SemanticRole::Secondary, ctx.dark));
    let (hf, pf, hb) = widget_toggle_interaction_colors(ctx.dark, ctx.palette.dark_text_polarity);
    let (da, ua) = press_anims(ctx.reduce_motion);
    let (cc, ck) = if matches!(ctx.palette.mode, WidgetRenderMode::Vibrant | WidgetRenderMode::Clear) {
        let (tc, tf, ..) = widget_calendar_colors(ctx.dark, ctx.palette.dark_text_polarity, true); (tc, tf)
    } else {
        (resolve_role_color(ctx.palette, SemanticRole::Accent, ctx.dark), resolve_role_color(ctx.palette, SemanticRole::OnColor, ctx.dark))
    };
    let ring = resolve_role_color(ctx.palette, SemanticRole::Tertiary, ctx.dark);
    let cb = ctx.on_action.clone();
    let bc = col().key(format!("{key}-box")).size(18.0, 18.0).radius(9.0).center().shrink_by(0.0);
    let bc = if checked { bc.fill(cc).border(1.5, cc).child(icon(icon_for_sf_symbol(SfSymbol::Checkmark), 10.5).color(ck)) } else { bc.border(1.5, ring) };
    let mut c = row().key(key).role("checkbox").label(if label.is_empty() { "Toggle" } else { label }).w_full().min_h(26.0).px(4.0).gap(8.0)
        .radius(8.0).continuous_corners().border(1.0, Color::TRANSPARENT).hover_fill(hf).press_fill(pf).hover_border(hb)
        .cursor(Cursor::Pointer).press_scale(if ctx.reduce_motion { 1.0 } else { 0.985 }).press_motion(da, ua)
        .items_center().hit().on_press(TxHandler::any(move |_| { if let Some(h) = &cb { h(token.clone()); } })).child(bc);
    if !label.is_empty() {
        c = c.child(text(label.to_string()).key(format!("{key}-lbl")).font(TextStyle::new(12.0, if checked { 450.0 } else { 520.0 })).color(if checked { sec } else { pri }).truncate());
    }
    c
}

pub(super) struct NotePadSpec<'a> {
    pub text_val: &'a str, pub placeholder: &'a str, pub slot_id: &'a str, pub font_size_dip: f32,
    pub min_height_dip: f32, pub role: SemanticRole, pub title: &'a str, pub compact: bool,
    pub show_copy: bool, pub show_clear: bool, pub copied: bool,
    pub copy_token: Option<CallbackToken>, pub clear_token: Option<CallbackToken>,
}

fn render_notes_hdr_btn(key: &str, sym: SfSymbol, lbl: &str, tok: CallbackToken, compact: bool, hdr: NotesHeaderColors, ctx: &PrimitiveCtx<'_>) -> El {
    let (da, ua) = press_anims(ctx.reduce_motion);
    let (cb, dim, ico) = (ctx.on_action.clone(), if compact { 24.0 } else { 26.0 }, if compact { 16.0 } else { 17.0 });
    let base = row().key(key).role("button").label(lbl).size(dim, dim).radius(dim * 0.5).continuous_corners().center().shrink_by(0.0)
        .fill(Color::TRANSPARENT).hover_fill(hdr.btn_hover).press_fill(hdr.btn_press).cursor(Cursor::Pointer)
        .press_scale(if ctx.reduce_motion { 1.0 } else { 0.92 }).press_motion(da, ua).hit();
    let btn = if ctx.note_edits.is_some() {
        base.on_press(move |st: &mut DesktopWidgetsState, tx: &mut Tx| { flush_and_blur_focused_notepad(st, tx, true); if let Some(h) = &cb { h(tok.clone()); } })
    } else {
        base.on_press(TxHandler::any(move |_| { if let Some(h) = &cb { h(tok.clone()); } }))
    };
    btn.child(icon(icon_for_sf_symbol(sym), ico).key(format!("{key}-ico")).color(hdr.icon_ink))
}

pub(super) fn render_notepad_node(key: &str, spec: NotePadSpec<'_>, ctx: &PrimitiveCtx<'_>) -> El {
    let focused = ctx.focused_notepad_instance == Some(ctx.instance_id);
    let hdr_dark = if ctx.palette.mode == WidgetRenderMode::FullColor { ctx.palette.dark_text_polarity } else { ctx.dark };
    let hdr = widget_notes_header_colors(ctx.palette.mode, hdr_dark, resolve_role_color(ctx.palette, SemanticRole::Primary, ctx.dark));
    let pad_box = render_notepad_body(key, &spec, focused, hdr, ctx);
    if spec.title.is_empty() { return pad_box; }

    let (hdr_h, gap, ico_sz, title_sz) = if spec.compact { (34.0, 5.0, 14.5, 12.5) } else { (36.0, 6.0, 15.5, 13.0) };
    let hdr_key = if ctx.palette.mode == WidgetRenderMode::FullColor { format!("{key}-hdr-yellow") } else { format!("{key}-hdr") };
    let mut title_el = text(spec.title.to_string()).key(format!("{key}-hdr-title")).font(TextStyle::new(title_sz, 680.0)).color(hdr.ink).grow(1.0).min_w(0.0).truncate();
    if hdr.text_shadow.a > 0.0 { title_el = title_el.text_shadow(0.0, 0.5, 1.5, hdr.text_shadow); }
    let mut hrow = row().key(hdr_key).w_full().h(hdr_h).pl(14.0).pr(10.0).gap(gap).items_center().gradient(hdr.bg_top, hdr.bg_bottom)
        .child(icon(icon_for_sf_symbol(SfSymbol::Folder), ico_sz).key(format!("{key}-hdr-ico")).color(hdr.ink)).child(title_el);

    if spec.copied && !spec.compact {
        let txt = match ctx.locale { UiLocale::ZhCn => "已复制", UiLocale::ZhTw | UiLocale::ZhHk => "已複製", UiLocale::EnUs => "Copied" };
        hrow = hrow.child(row().key(format!("{key}-copied")).h(20.0).px(6.0).center().radius(10.0).continuous_corners().fill(hdr.pill_bg)
            .child(text(txt).key(format!("{key}-copied-txt")).font(TextStyle::new(11.0, 600.0)).color(hdr.ink)));
    }
    if spec.show_copy && let Some(tok) = spec.copy_token.clone() {
        let lbl = match ctx.locale { UiLocale::ZhCn => "复制备忘录", UiLocale::ZhTw | UiLocale::ZhHk => "複製備忘錄", UiLocale::EnUs => "Copy note" };
        hrow = hrow.child(render_notes_hdr_btn(&format!("{key}-copy-btn"), SfSymbol::Clipboard, lbl, tok, spec.compact, hdr, ctx));
    }
    if spec.show_clear && let Some(tok) = spec.clear_token.clone() {
        let lbl = match ctx.locale { UiLocale::ZhCn => "清空备忘录", UiLocale::ZhTw | UiLocale::ZhHk => "清空備忘錄", UiLocale::EnUs => "Clear note" };
        hrow = hrow.child(render_notes_hdr_btn(&format!("{key}-clear-btn"), SfSymbol::Trash, lbl, tok, spec.compact, hdr, ctx));
    }
    let sep = el().key(format!("{key}-sep")).w_full().h(if focused { 1.5 } else { 1.0 }).fill(if focused { hdr.sep_focused } else { hdr.sep }).a11y_hidden();
    col().key(key).w_full().h_full().child(hrow).child(sep).child(pad_box)
}

fn render_notepad_body(key: &str, spec: &NotePadSpec<'_>, focused: bool, hdr: NotesHeaderColors, ctx: &PrimitiveCtx<'_>) -> El {
    let (inst_id, ink, ph) = (ctx.instance_id, resolve_role_color(ctx.palette, spec.role, ctx.dark), resolve_role_color(ctx.palette, SemanticRole::Secondary, ctx.dark));
    let (ph_col, font_size, min_h) = (ph.alpha((ph.a * 0.75).clamp(0.0, 1.0)), spec.font_size_dip.clamp(11.0, 24.0), spec.min_height_dip.clamp(36.0, 280.0));
    let inner = if let Some(edits) = ctx.note_edits {
        let fallback_edit;
        let edit_ref = if let Some(ed) = edits.get(&inst_id) { ed } else { fallback_edit = new_multiline_note_edit(spec.text_val); &fallback_edit };
        let (slot_owned, slot_blur) = (spec.slot_id.to_string(), spec.slot_id.to_string());
        text_input(edit_ref, TextStyle::new(font_size, 430.0)).key(format!("{key}-notepad-input"))
            .label(if spec.placeholder.is_empty() { "Quick Note" } else { spec.placeholder })
            .w_full().grow(1.0).min_w(0.0).min_h((min_h - 24.0).max(24.0)).return_inserts_newline(true).reveal_caret_on_focus(true)
            .input_budget(InputBudget::chars(MAX_WIDGET_STRING_BYTES / 2)).color(ink).caret(hdr.caret, hdr.caret.alpha(0.28)).placeholder(spec.placeholder, ph_col).cursor(Cursor::Text)
            .on_edit_opt(move |st: &mut DesktopWidgetsState| st.note_edits.get_mut(&inst_id))
            .on_focus_change(move |st: &mut DesktopWidgetsState, is_foc, tx| {
                st.note_slot_ids.insert(inst_id, slot_blur.clone());
                if is_foc { st.focused_notepad_instance = Some(inst_id); } else {
                    flush_notepad_instance(st, inst_id, &slot_blur);
                    if st.focused_notepad_instance == Some(inst_id) {
                        st.focused_notepad_instance = None;
                        if let Some(cb) = &st.callbacks.on_release_keyboard_focus { cb(); }
                    }
                }
                tx.wake_after(Duration::ZERO);
            })
            .on_input_change(move |st: &mut DesktopWidgetsState, _| {
                st.note_slot_ids.insert(inst_id, slot_owned.clone());
                if let Some(ed) = st.note_edits.get(&inst_id) {
                    let updated = clamp_utf8_bytes(&ed.text, MAX_WIDGET_STRING_BYTES);
                    st.note_edit_synced_text.insert(inst_id, updated.clone());
                    st.note_edit_pending_text.insert(inst_id, (updated.clone(), Instant::now()));
                    st.bump_note_edit_rev(inst_id);
                    if let Some(cb) = &st.callbacks.on_note_text_change { cb(inst_id, slot_owned.clone(), updated); }
                }
            })
            .on_input_key(move |st: &mut DesktopWidgetsState, ev: &KeyEvent, tx: &mut Tx| {
                if ev.key == Key::Escape { flush_and_blur_focused_notepad(st, tx, true); return true; }
                false
            })
    } else {
        let is_empty = spec.text_val.trim().is_empty();
        let preview = text(if is_empty { spec.placeholder } else { spec.text_val }.to_string()).key(format!("{key}-notepad-preview"))
            .role("textbox").font(TextStyle::new(font_size, 430.0)).color(if is_empty { ph_col } else { ink }).w_full().grow(1.0);
        if min_h >= 180.0 { preview.max_lines(12) } else { preview.max_lines(4) }
    };
    col().key(format!("{key}-notepad-box")).w_full().grow(1.0).min_w(0.0).min_h(min_h).pl(14.0).pr(14.0)
        .pt(if spec.compact { 9.0 } else { 11.0 }).pb(14.0).fill(if focused { hdr.body_focused } else { Color::TRANSPARENT })
        .hover_fill(if focused { hdr.body_focused } else { hdr.body_hover }).cursor(Cursor::Text).child(inner)
}

fn clamp_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes { return s.to_string(); }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) { end -= 1; }
    s[..end].to_string()
}

pub(super) fn flush_notepad_instance(st: &mut DesktopWidgetsState, inst_id: u64, slot_id: &str) {
    let eff_slot = st.note_slot_ids.get(&inst_id).cloned().unwrap_or_else(|| slot_id.to_string());
    let Some(ed) = st.note_edits.get_mut(&inst_id) else { return; };
    let _ = ed.finish_composition();
    let updated = clamp_utf8_bytes(&ed.text, MAX_WIDGET_STRING_BYTES);
    if st.note_edit_synced_text.get(&inst_id).is_some_and(|p| p == &updated) { return; }
    st.note_edit_synced_text.insert(inst_id, updated.clone());
    st.note_edit_pending_text.insert(inst_id, (updated.clone(), Instant::now()));
    st.bump_note_edit_rev(inst_id);
    if let Some(cb) = &st.callbacks.on_note_text_change { cb(inst_id, eff_slot, updated); }
}

pub(super) fn flush_and_blur_focused_notepad(st: &mut DesktopWidgetsState, tx: &mut Tx, release_os_focus: bool) -> bool {
    let focused = st.focused_notepad_instance.take();
    if let Some(inst_id) = focused {
        let slot = st.note_slot_ids.get(&inst_id).cloned().unwrap_or_else(|| "save_note".to_string());
        flush_notepad_instance(st, inst_id, &slot);
        tx.blur(); tx.wake_after(Duration::ZERO);
        if release_os_focus && let Some(cb) = &st.callbacks.on_release_keyboard_focus { cb(); }
    }
    let dirty_ids: Vec<(u64, String)> = st.note_edits.iter().filter_map(|(&id, ed)| {
        let synced = st.note_edit_synced_text.get(&id).map(String::as_str);
        (ed.is_composing() || synced != Some(ed.text.as_str())).then(|| (id, st.note_slot_ids.get(&id).cloned().unwrap_or_else(|| "save_note".to_string())))
    }).collect();
    for (id, slot) in &dirty_ids { flush_notepad_instance(st, *id, slot); }
    focused.is_some() || !dirty_ids.is_empty()
}

fn new_multiline_note_edit(text: &str) -> TextEdit {
    let mut ed = TextEdit::new(text);
    ed.set_return_inserts_newline(true);
    ed
}

fn find_notepad_info(node: &KeyedWidgetNode) -> Option<(String, String)> {
    match &node.node {
        WidgetNode::NotePad { text, slot_id, .. } => Some((text.clone(), slot_id.clone())),
        WidgetNode::Column { children, .. } | WidgetNode::Row { children, .. } | WidgetNode::ZStack { children } => children.iter().find_map(find_notepad_info),
        WidgetNode::CardSection { child, .. } => find_notepad_info(child),
        _ => None,
    }
}

pub(crate) fn sync_note_edits_from_cards(state: &mut DesktopWidgetsState) {
    let mut live_ids = HashSet::new();
    for card in &state.cards {
        let Some(entry) = card.active_entry() else { continue; };
        let inst_id = entry.instance_id;
        live_ids.insert(inst_id);
        let Some(tree) = &entry.tree else { continue; };
        if let Some((incoming, slot_id)) = find_notepad_info(&tree.root) {
            state.note_slot_ids.insert(inst_id, slot_id);
            let is_focused = state.focused_notepad_instance == Some(inst_id);
            let prev_synced = state.note_edit_synced_text.get(&inst_id).cloned();
            if let Some((pending, since)) = state.note_edit_pending_text.get(&inst_id).cloned() {
                if incoming == pending {
                    state.note_edit_pending_text.remove(&inst_id);
                    state.note_edit_synced_text.insert(inst_id, incoming);
                    continue;
                }
                if since.elapsed() < Duration::from_secs(2) { continue; }
                state.note_edit_pending_text.remove(&inst_id);
            }
            let mut bumped = false;
            if let Some(ed) = state.note_edits.get_mut(&inst_id) {
                if !is_focused && prev_synced.as_deref() != Some(incoming.as_str()) {
                    *ed = new_multiline_note_edit(&incoming);
                    state.note_edit_synced_text.insert(inst_id, incoming);
                    bumped = true;
                }
            } else {
                state.note_edits.insert(inst_id, new_multiline_note_edit(&incoming));
                state.note_edit_synced_text.insert(inst_id, incoming);
                bumped = true;
            }
            if bumped {
                let rev = state.note_edit_revs.entry(inst_id).or_insert(0);
                *rev = rev.wrapping_add(1);
            }
        }
    }
    state.note_edits.retain(|id, _| live_ids.contains(id));
    state.note_edit_synced_text.retain(|id, _| live_ids.contains(id));
    state.note_edit_pending_text.retain(|id, _| live_ids.contains(id));
    state.note_slot_ids.retain(|id, _| live_ids.contains(id));
    state.note_edit_revs.retain(|id, _| live_ids.contains(id));
    if let Some(foc) = state.focused_notepad_instance && !live_ids.contains(&foc) { state.focused_notepad_instance = None; }
}

pub(super) fn active_live_clock_sweep(s: &DesktopWidgetsState) -> Option<bool> {
    if !s.clock_live_enabled || s.aod_mode { return None; }
    let (mut found, mut sweep) = (false, false);
    for card in &s.cards {
        if let Some(e) = card.active_entry() && let Some(t) = &e.tree && let Some(sw) = tree_live_clock_sweep(&t.root) {
            found = true; sweep |= sw;
        }
    }
    found.then_some(sweep)
}

fn tree_live_clock_sweep(node: &KeyedWidgetNode) -> Option<bool> {
    match &node.node {
        WidgetNode::AnalogClock { live: true, sweep_seconds, show_seconds, .. } => Some(*sweep_seconds && *show_seconds),
        WidgetNode::Column { children, .. } | WidgetNode::Row { children, .. } | WidgetNode::ZStack { children } => {
            let (mut found, mut sweep) = (false, false);
            for c in children { if let Some(sw) = tree_live_clock_sweep(c) { found = true; sweep |= sw; } }
            found.then_some(sweep)
        }
        WidgetNode::CardSection { child, .. } => tree_live_clock_sweep(child),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use rune::{Env, Ime, Runtime};
    use shell_widget_ir::{KeyedWidgetNode, WidgetBackground, WidgetHealthState, WidgetNode, WidgetSize, WidgetTree};
    use super::*;
    use crate::widget_renderer::{DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState, desktop_widgets_view};

    fn make_notepad_card(inst_id: u64, txt: &str) -> DesktopWidgetCardView {
        let tree = Arc::new(WidgetTree {
            manifest_id: "notes_quick".into(), size: WidgetSize::Medium,
            background: WidgetBackground::Gradient { from_rgb: [36, 36, 40], to_rgb: [27, 27, 31], angle_deg: 180.0 },
            next_refresh_secs: 300, smart_relevance_score: 0.8, skeleton_loading: false,
            root: KeyedWidgetNode::new("pad", WidgetNode::NotePad {
                text: txt.into(), placeholder: "placeholder".into(), slot_id: "save_note".into(),
                font_size_dip: 12.5, min_height_dip: 96.0, role: SemanticRole::Primary, title: "快速备忘录".into(),
                compact: false, show_copy: !txt.is_empty(), show_clear: !txt.is_empty(), copied: false,
                copy_token: Some(CallbackToken::new(inst_id, 1, "note_copy")), clear_token: Some(CallbackToken::new(inst_id, 1, "note_clear")),
            }),
        });
        DesktopWidgetCardView {
            card_id: 1, x_dip: 24.0, y_dip: 44.0, size: WidgetSize::Medium, mode_override: None, smart_rotate_enabled: false, active_index: 0,
            entries: vec![DesktopWidgetItemView { instance_id: inst_id, widget_id: "notes_quick".into(), display_name: "快速备忘录".into(), enabled: true, tree: Some(tree), health: WidgetHealthState::Ok { render_us: 10 }, ui_issues: Vec::new() }],
        }
    }

    #[test]
    fn window_blur_commits_ime_saves_text_and_ignores_stale_worker_echo() {
        let (saved, released) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(0u32)));
        let (saved_cb, released_cb) = (Arc::clone(&saved), Arc::clone(&released));
        let mut st = DesktopWidgetsState::new([0.0, 0.0, 800.0, 400.0], true, false);
        st.callbacks.on_note_text_change = Some(Arc::new(move |id, _slot, txt| saved_cb.lock().unwrap().push((id, txt))));
        st.callbacks.on_release_keyboard_focus = Some(Arc::new(move || *released_cb.lock().unwrap() += 1));
        st.sync_cards_preserving_motion(vec![make_notepad_card(10, "")]);
        let mut rt = Runtime::new(st, desktop_widgets_view, (800.0, 400.0), Env::new(true, 1.0));
        rt.window_focus(true); rt.frame(0.0);
        let (x, y) = rt.find("w10-pad-notepad-input").expect("notepad input box");
        rt.pointer_down(x, y); rt.pointer_up(x, y); rt.frame(0.016);
        assert_eq!(rt.state.focused_notepad_instance, Some(10));
        rt.ime(Ime::Commit("你好".into())); rt.ime(Ime::Preedit("shijie".into(), Some((6, 6)), Vec::new())); rt.frame(0.032);
        rt.window_focus(false); rt.frame(0.048);
        assert_eq!(rt.state.focused_notepad_instance, None);
        assert!(*released.lock().unwrap() >= 1);
        assert_eq!(rt.state.note_edits.get(&10).map(|e| e.text.as_str()), Some("你好shijie"));
        assert_eq!(saved.lock().unwrap().last().map(|p| p.1.as_str()), Some("你好shijie"));
        rt.update(|s, _| s.sync_cards_preserving_motion(vec![make_notepad_card(10, "")]));
        assert_eq!(rt.state.note_edits.get(&10).map(|e| e.text.as_str()), Some("你好shijie"));
    }
}
