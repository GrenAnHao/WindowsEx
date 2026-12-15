//! Interactive widget buttons, toggles, and inline editable Quick Scratchpad renderer.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::{
    Anim, Color, Cursor, El, Key, KeyEvent, Spring, TextEdit, TextStyle, Tx, TxHandler, col, el,
    icon, row, text, text_input,
};
use shell_widget_ir::{
    CallbackToken, KeyedWidgetNode, SemanticRole, SfSymbol, WidgetNode, WidgetRenderMode,
};

use crate::colors::{
    NotesHeaderColors, widget_button_interaction_colors, widget_calendar_colors,
    widget_notes_header_colors, widget_toggle_interaction_colors,
};
use crate::i18n::UiLocale;
use crate::motion::{SPRING_GLASS_PRESS_DOWN, SPRING_GLASS_PRESS_RELEASE};

use super::DesktopWidgetsState;
use super::mode_color::resolve_role_color;
use super::primitives::{AlphaScaleExt, PrimitiveCtx};
use super::symbols::icon_for_sf_symbol;

/// Emitted whenever a user types or clears text inside a `WidgetNode::NotePad` scratchpad:
/// `(instance_id, slot_id, updated_text)`.
pub type WidgetNoteTextChangeCallback = Arc<dyn Fn(u64, String, String) + Send + Sync>;

/// Parameters describing one declarative [`WidgetNode::Button`] primitive.
pub(super) struct ButtonSpec<'a> {
    pub label: &'a str,
    pub sym: Option<SfSymbol>,
    pub token: CallbackToken,
    pub min_width_dip: f32,
    pub min_height_dip: f32,
    pub role: SemanticRole,
    pub pill: bool,
}

fn button_press_animations(reduce_motion: bool) -> (Anim, Anim) {
    if reduce_motion {
        (Spring::NONE.into(), Spring::NONE.into())
    } else {
        (
            SPRING_GLASS_PRESS_DOWN.into(),
            SPRING_GLASS_PRESS_RELEASE.into(),
        )
    }
}

/// Renders an interactive widget button with unmistakable hover/press fill, border rim,
/// tactile press-down compression, and pointing-hand cursor feedback.
pub(super) fn render_button(key: &str, spec: ButtonSpec<'_>, ctx: &PrimitiveCtx<'_>) -> El {
    let bg = resolve_role_color(ctx.palette, SemanticRole::PlatterFill, ctx.dark);
    let fg = resolve_role_color(ctx.palette, spec.role, ctx.dark);
    let accent_opt = matches!(
        spec.role,
        SemanticRole::Accent
            | SemanticRole::Warning
            | SemanticRole::Positive
            | SemanticRole::Critical
    )
    .then_some(fg);
    let (rest_border, hover_fill, press_fill, hover_border, press_border) =
        widget_button_interaction_colors(ctx.dark, ctx.palette.dark_text_polarity, accent_opt);
    let (down_anim, up_anim) = button_press_animations(ctx.reduce_motion);

    let is_icon_circle = spec.label.is_empty() && spec.pill;
    let circle_dim = spec.min_width_dip.max(spec.min_height_dip).max(28.0);
    let radius = if is_icon_circle {
        circle_dim * 0.5
    } else if spec.pill {
        (spec.min_height_dip * 0.5).max(12.0)
    } else {
        8.0
    };
    let cb = ctx.on_action.clone();
    let label_str = if spec.label.is_empty() {
        spec.sym.map_or("Button", |s| s.as_name()).to_string()
    } else {
        spec.label.to_string()
    };

    let token = spec.token;
    let mut btn = row()
        .key(key)
        .role("button")
        .label(label_str)
        .center()
        .radius(radius)
        .continuous_corners()
        .fill(bg)
        .border(1.0, rest_border)
        .hover_fill(hover_fill)
        .press_fill(press_fill)
        .hover_border(hover_border)
        .press_border(press_border)
        .cursor(Cursor::Pointer)
        .hover_scale(if ctx.reduce_motion { 1.0 } else { 1.03 })
        .press_scale(if ctx.reduce_motion { 1.0 } else { 0.95 })
        .press_motion(down_anim, up_anim)
        .hit()
        .on_press(TxHandler::any(move |_| {
            if let Some(handler) = &cb {
                handler(token.clone());
            }
        }));

    btn = if is_icon_circle {
        btn.size(circle_dim, circle_dim)
    } else {
        btn.min_w(spec.min_width_dip.max(1.0))
            .min_h(spec.min_height_dip.max(1.0))
            .px(9.0)
            .gap(4.0)
    };

    if let Some(s) = spec.sym {
        btn = btn.child(
            icon(icon_for_sf_symbol(s), 13.0)
                .key(format!("{key}-ico"))
                .color(fg),
        );
    }
    if !spec.label.is_empty() {
        btn = btn.child(
            text(spec.label.to_string())
                .key(format!("{key}-lbl"))
                .font(TextStyle::new(11.5, 600.0))
                .color(fg)
                .truncate(),
        );
    }
    btn
}

/// Renders an interactive reminder/checklist toggle row with crisp hover highlight, active press
/// feedback, and pointing-hand cursor.
pub(super) fn render_toggle(
    key: &str,
    label: &str,
    checked: bool,
    token: CallbackToken,
    ctx: &PrimitiveCtx<'_>,
) -> El {
    let pri = resolve_role_color(ctx.palette, SemanticRole::Primary, ctx.dark)
        .alpha_scale(ctx.palette.aod_dim_alpha);
    let sec = resolve_role_color(ctx.palette, SemanticRole::Secondary, ctx.dark)
        .alpha_scale(ctx.palette.aod_dim_alpha);
    let (hover_fill, press_fill, hover_border) =
        widget_toggle_interaction_colors(ctx.dark, ctx.palette.dark_text_polarity);
    let (down_anim, up_anim) = button_press_animations(ctx.reduce_motion);
    let is_monochrome = matches!(
        ctx.palette.mode,
        WidgetRenderMode::Vibrant | WidgetRenderMode::Clear
    );
    let (circle_col, check_ink) = if is_monochrome {
        let (today_c, today_fg, _, _, _) =
            widget_calendar_colors(ctx.dark, ctx.palette.dark_text_polarity, true);
        (today_c, today_fg)
    } else {
        (
            resolve_role_color(ctx.palette, SemanticRole::Accent, ctx.dark),
            resolve_role_color(ctx.palette, SemanticRole::OnColor, ctx.dark),
        )
    };
    let ring_col = resolve_role_color(ctx.palette, SemanticRole::Tertiary, ctx.dark);
    let cb = ctx.on_action.clone();
    let a11y_label = if label.is_empty() {
        "Toggle".to_string()
    } else {
        label.to_string()
    };

    let mut checkbox_circle = col()
        .key(format!("{key}-box"))
        .size(18.0, 18.0)
        .radius(9.0)
        .center()
        .shrink_by(0.0);
    checkbox_circle = if checked {
        checkbox_circle
            .fill(circle_col)
            .border(1.5, circle_col)
            .child(icon(icon_for_sf_symbol(SfSymbol::Checkmark), 10.5).color(check_ink))
    } else {
        checkbox_circle.border(1.5, ring_col)
    };

    let mut container = row()
        .key(key)
        .role("checkbox")
        .label(a11y_label)
        .w_full()
        .min_h(26.0)
        .px(4.0)
        .gap(8.0)
        .radius(8.0)
        .continuous_corners()
        .border(1.0, Color::TRANSPARENT)
        .hover_fill(hover_fill)
        .press_fill(press_fill)
        .hover_border(hover_border)
        .cursor(Cursor::Pointer)
        .press_scale(if ctx.reduce_motion { 1.0 } else { 0.985 })
        .press_motion(down_anim, up_anim)
        .items_center()
        .hit()
        .on_press(TxHandler::any(move |_| {
            if let Some(handler) = &cb {
                handler(token.clone());
            }
        }))
        .child(checkbox_circle);

    if !label.is_empty() {
        container = container.child(
            text(label.to_string())
                .key(format!("{key}-lbl"))
                .font(TextStyle::new(12.0, if checked { 450.0 } else { 520.0 }))
                .color(if checked { sec } else { pri })
                .truncate(),
        );
    }
    container
}

/// Parameters describing an inline editable [`WidgetNode::NotePad`] primitive.
pub(super) struct NotePadSpec<'a> {
    pub text_val: &'a str,
    pub placeholder: &'a str,
    pub slot_id: &'a str,
    pub font_size_dip: f32,
    pub min_height_dip: f32,
    pub role: SemanticRole,
    pub title: &'a str,
    pub compact: bool,
    pub show_copy: bool,
    pub show_clear: bool,
    pub copied: bool,
    pub copy_token: Option<CallbackToken>,
    pub clear_token: Option<CallbackToken>,
}

fn render_notes_header_icon_btn(
    key: &str,
    sym: SfSymbol,
    a11y_label: &str,
    token: CallbackToken,
    compact: bool,
    hdr: NotesHeaderColors,
    ctx: &PrimitiveCtx<'_>,
) -> El {
    let (down_anim, up_anim) = button_press_animations(ctx.reduce_motion);
    let cb = ctx.on_action.clone();
    let btn_dim = if compact { 24.0 } else { 26.0 };
    let ico_sz = if compact { 16.0 } else { 17.0 };
    let base = row()
        .key(key)
        .role("button")
        .label(a11y_label)
        .size(btn_dim, btn_dim)
        .radius(btn_dim * 0.5)
        .continuous_corners()
        .center()
        .shrink_by(0.0)
        .fill(Color::TRANSPARENT)
        .hover_fill(hdr.btn_hover)
        .press_fill(hdr.btn_press)
        .cursor(Cursor::Pointer)
        .press_scale(if ctx.reduce_motion { 1.0 } else { 0.92 })
        .press_motion(down_anim, up_anim)
        .hit();
    let btn = if ctx.note_edits.is_some() {
        base.on_press(move |st: &mut DesktopWidgetsState, tx: &mut Tx| {
            flush_and_blur_focused_notepad(st, tx, true);
            if let Some(handler) = &cb {
                handler(token.clone());
            }
        })
    } else {
        base.on_press(TxHandler::any(move |_| {
            if let Some(handler) = &cb {
                handler(token.clone());
            }
        }))
    };
    btn.child(
        icon(icon_for_sf_symbol(sym), ico_sz)
            .key(format!("{key}-ico"))
            .color(hdr.icon_ink),
    )
}

/// Renders an official Apple Notes-style scratchpad: full-bleed signature header bar, hairline
/// separator, and seamless paper editing area (`text_input` on desktop, static preview elsewhere).
pub(super) fn render_notepad_node(
    key: &str,
    spec: NotePadSpec<'_>,
    ctx: &PrimitiveCtx<'_>,
) -> El {
    let focused = ctx.focused_notepad_instance == Some(ctx.instance_id);
    let header_primary_ink =
        resolve_role_color(ctx.palette, SemanticRole::Primary, ctx.dark)
            .alpha_scale(ctx.palette.aod_dim_alpha);
    let header_dark = if ctx.palette.mode == WidgetRenderMode::FullColor {
        ctx.palette.dark_text_polarity
    } else {
        ctx.dark
    };
    let hdr = widget_notes_header_colors(ctx.palette.mode, header_dark, header_primary_ink);
    let pad_box = render_notepad_body(key, &spec, focused, hdr, ctx);
    if spec.title.is_empty() {
        return pad_box;
    }

    let header_row = render_notepad_header(key, &spec, hdr, ctx);
    let sep = el()
        .key(format!("{key}-sep"))
        .w_full()
        .h(if focused { 1.5 } else { 1.0 })
        .fill(if focused { hdr.sep_focused } else { hdr.sep })
        .a11y_hidden();

    col()
        .key(key)
        .w_full()
        .h_full()
        .child(header_row)
        .child(sep)
        .child(pad_box)
}

fn render_notepad_body(
    key: &str,
    spec: &NotePadSpec<'_>,
    focused: bool,
    hdr: NotesHeaderColors,
    ctx: &PrimitiveCtx<'_>,
) -> El {
    let inst_id = ctx.instance_id;
    let ink = resolve_role_color(ctx.palette, spec.role, ctx.dark)
        .alpha_scale(ctx.palette.aod_dim_alpha);
    let placeholder_col = resolve_role_color(ctx.palette, SemanticRole::Secondary, ctx.dark)
        .alpha_scale(ctx.palette.aod_dim_alpha * 0.75);
    let font_size = spec.font_size_dip.clamp(11.0, 24.0);
    let min_h = spec.min_height_dip.clamp(36.0, 280.0);

    let inner = if let Some(edits) = ctx.note_edits {
        let fallback_edit;
        let edit_ref = if let Some(ed) = edits.get(&inst_id) {
            ed
        } else {
            fallback_edit = new_multiline_note_edit(spec.text_val);
            &fallback_edit
        };
        let slot_owned = spec.slot_id.to_string();
        let slot_blur = slot_owned.clone();
        let label = if spec.placeholder.is_empty() {
            "Quick Note"
        } else {
            spec.placeholder
        };
        text_input(edit_ref, TextStyle::new(font_size, 430.0))
            .key(format!("{key}-notepad-input"))
            .label(label)
            .w_full()
            .grow(1.0)
            .min_w(0.0)
            .min_h((min_h - 24.0).max(24.0))
            .return_inserts_newline(true)
            .reveal_caret_on_focus(true)
            .color(ink)
            .caret(hdr.caret, hdr.caret.alpha(0.28))
            .placeholder(spec.placeholder, placeholder_col)
            .cursor(Cursor::Text)
            .on_edit_opt(move |st: &mut DesktopWidgetsState| st.note_edits.get_mut(&inst_id))
            .on_focus_change(move |st: &mut DesktopWidgetsState, is_focused, tx| {
                if is_focused {
                    st.focused_notepad_instance = Some(inst_id);
                } else {
                    flush_notepad_instance(st, inst_id, &slot_blur);
                    if st.focused_notepad_instance == Some(inst_id) {
                        st.focused_notepad_instance = None;
                        if let Some(cb) = &st.callbacks.on_release_keyboard_focus {
                            cb();
                        }
                    }
                }
                tx.wake_after(Duration::ZERO);
            })
            .on_input_change(move |st: &mut DesktopWidgetsState, _tx| {
                if let Some(ed) = st.note_edits.get(&inst_id) {
                    let updated = ed.text.clone();
                    st.note_edit_synced_text.insert(inst_id, updated.clone());
                    st.note_edit_pending_text
                        .insert(inst_id, (updated.clone(), Instant::now()));
                    if let Some(cb) = &st.callbacks.on_note_text_change {
                        cb(inst_id, slot_owned.clone(), updated);
                    }
                }
            })
            .on_input_key(
                move |st: &mut DesktopWidgetsState, ev: &KeyEvent, tx: &mut Tx| {
                    if ev.key == Key::Escape {
                        flush_and_blur_focused_notepad(st, tx, true);
                        return true;
                    }
                    false
                },
            )
    } else {
        let is_empty = spec.text_val.trim().is_empty();
        let display_txt = if is_empty {
            spec.placeholder
        } else {
            spec.text_val
        };
        let mut preview = text(display_txt.to_string())
            .key(format!("{key}-notepad-preview"))
            .role("textbox")
            .font(TextStyle::new(font_size, 430.0))
            .color(if is_empty { placeholder_col } else { ink })
            .w_full()
            .grow(1.0);
        if min_h >= 180.0 {
            preview = preview.max_lines(12);
        } else {
            preview = preview.max_lines(4);
        }
        preview
    };

    col()
        .key(format!("{key}-notepad-box"))
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(min_h)
        .pl(14.0)
        .pr(14.0)
        .pt(if spec.compact { 9.0 } else { 11.0 })
        .pb(14.0)
        .fill(if focused { hdr.body_focused } else { Color::TRANSPARENT })
        .hover_fill(if focused { hdr.body_focused } else { hdr.body_hover })
        .cursor(Cursor::Text)
        .child(inner)
}

fn render_notepad_header(
    key: &str,
    spec: &NotePadSpec<'_>,
    hdr: NotesHeaderColors,
    ctx: &PrimitiveCtx<'_>,
) -> El {
    let (hdr_h, gap, ico_sz, title_sz) = if spec.compact {
        (34.0, 5.0, 14.5, 12.5)
    } else {
        (36.0, 6.0, 15.5, 13.0)
    };
    let hdr_key = if ctx.palette.mode == WidgetRenderMode::FullColor {
        format!("{key}-hdr-yellow")
    } else {
        format!("{key}-hdr")
    };
    let mut title_el = text(spec.title.to_string())
        .key(format!("{key}-hdr-title"))
        .font(TextStyle::new(title_sz, 680.0))
        .color(hdr.ink)
        .grow(1.0)
        .min_w(0.0)
        .truncate();
    if hdr.text_shadow.a > 0.0 {
        title_el = title_el.text_shadow(0.0, 0.5, 1.5, hdr.text_shadow);
    }
    let mut header_row = row()
        .key(hdr_key)
        .w_full()
        .h(hdr_h)
        .pl(14.0)
        .pr(10.0)
        .gap(gap)
        .items_center()
        .gradient(hdr.bg_top, hdr.bg_bottom)
        .child(
            icon(icon_for_sf_symbol(SfSymbol::Folder), ico_sz)
                .key(format!("{key}-hdr-ico"))
                .color(hdr.ink),
        )
        .child(title_el);

    if spec.copied && !spec.compact {
        let copied_txt = match ctx.locale {
            UiLocale::ZhCn => "已复制",
            UiLocale::ZhTw | UiLocale::ZhHk => "已複製",
            UiLocale::EnUs => "Copied",
        };
        header_row = header_row.child(
            row()
                .key(format!("{key}-copied"))
                .h(20.0)
                .px(6.0)
                .center()
                .radius(10.0)
                .continuous_corners()
                .fill(hdr.pill_bg)
                .child(
                    text(copied_txt)
                        .key(format!("{key}-copied-txt"))
                        .font(TextStyle::new(11.0, 600.0))
                        .color(hdr.ink),
                ),
        );
    }

    if spec.show_copy
        && let Some(tok) = spec.copy_token.clone()
    {
        let lbl = match ctx.locale {
            UiLocale::ZhCn => "复制备忘录",
            UiLocale::ZhTw | UiLocale::ZhHk => "複製備忘錄",
            UiLocale::EnUs => "Copy note",
        };
        header_row = header_row.child(render_notes_header_icon_btn(
            &format!("{key}-copy-btn"),
            SfSymbol::Clipboard,
            lbl,
            tok,
            spec.compact,
            hdr,
            ctx,
        ));
    }

    if spec.show_clear
        && let Some(tok) = spec.clear_token.clone()
    {
        let lbl = match ctx.locale {
            UiLocale::ZhCn => "清空备忘录",
            UiLocale::ZhTw | UiLocale::ZhHk => "清空備忘錄",
            UiLocale::EnUs => "Clear note",
        };
        header_row = header_row.child(render_notes_header_icon_btn(
            &format!("{key}-clear-btn"),
            SfSymbol::Trash,
            lbl,
            tok,
            spec.compact,
            hdr,
            ctx,
        ));
    }

    header_row
}

/// Flushes IME preedit and persists `inst_id`'s scratchpad buffer if it differs from the last sync.
pub(super) fn flush_notepad_instance(st: &mut DesktopWidgetsState, inst_id: u64, slot_id: &str) {
    let Some(ed) = st.note_edits.get_mut(&inst_id) else {
        return;
    };
    let _ = ed.finish_composition();
    let updated = ed.text.clone();
    let unchanged = st
        .note_edit_synced_text
        .get(&inst_id)
        .is_some_and(|prev| prev == &updated);
    if unchanged {
        return;
    }
    st.note_edit_synced_text.insert(inst_id, updated.clone());
    st.note_edit_pending_text
        .insert(inst_id, (updated.clone(), Instant::now()));
    if let Some(cb) = &st.callbacks.on_note_text_change {
        cb(inst_id, slot_id.to_string(), updated);
    }
}

/// Commits IME/text for the focused (or any dirty) scratchpad, blurs focus, and optionally
/// restores Win32 `WS_EX_NOACTIVATE`.
pub(super) fn flush_and_blur_focused_notepad(
    st: &mut DesktopWidgetsState,
    tx: &mut Tx,
    release_os_focus: bool,
) -> bool {
    let focused = st.focused_notepad_instance.take();
    if let Some(inst_id) = focused {
        flush_notepad_instance(st, inst_id, "save_note");
        tx.blur();
        tx.wake_after(Duration::ZERO);
        if release_os_focus && let Some(cb) = &st.callbacks.on_release_keyboard_focus {
            cb();
        }
    }
    let dirty_ids: Vec<u64> = st
        .note_edits
        .iter()
        .filter_map(|(&id, ed)| {
            let synced = st.note_edit_synced_text.get(&id).map(String::as_str);
            (ed.is_composing() || synced != Some(ed.text.as_str())).then_some(id)
        })
        .collect();
    for id in &dirty_ids {
        flush_notepad_instance(st, *id, "save_note");
    }
    focused.is_some() || !dirty_ids.is_empty()
}

fn new_multiline_note_edit(text: &str) -> TextEdit {
    let mut ed = TextEdit::new(text);
    ed.set_return_inserts_newline(true);
    ed
}

fn find_notepad_text(node: &KeyedWidgetNode) -> Option<String> {
    match &node.node {
        WidgetNode::NotePad { text, .. } => Some(text.clone()),
        WidgetNode::Column { children, .. }
        | WidgetNode::Row { children, .. }
        | WidgetNode::ZStack { children } => children.iter().find_map(find_notepad_text),
        WidgetNode::CardSection { child, .. } => find_notepad_text(child),
        _ => None,
    }
}

/// Synchronizes per-instance `TextEdit` scratchpad buffers against mounted widget trees while
/// respecting active user editing and ignoring stale in-flight worker echoes.
pub(crate) fn sync_note_edits_from_cards(state: &mut DesktopWidgetsState) {
    let mut live_ids = HashSet::new();
    for card in &state.cards {
        for entry in &card.entries {
            let Some(tree) = &entry.tree else {
                continue;
            };
            let Some(incoming) = find_notepad_text(&tree.root) else {
                continue;
            };
            let inst_id = entry.instance_id;
            live_ids.insert(inst_id);
            let is_focused = state.focused_notepad_instance == Some(inst_id);
            let prev_synced = state.note_edit_synced_text.get(&inst_id).cloned();

            if let Some((pending, since)) = state.note_edit_pending_text.get(&inst_id).cloned() {
                if incoming == pending {
                    state.note_edit_pending_text.remove(&inst_id);
                    state.note_edit_synced_text.insert(inst_id, incoming);
                    continue;
                }
                if since.elapsed() < Duration::from_secs(2) {
                    continue;
                }
                state.note_edit_pending_text.remove(&inst_id);
            }

            if let Some(ed) = state.note_edits.get_mut(&inst_id) {
                if !is_focused && prev_synced.as_deref() != Some(incoming.as_str()) {
                    *ed = new_multiline_note_edit(&incoming);
                    state.note_edit_synced_text.insert(inst_id, incoming);
                }
            } else {
                state
                    .note_edits
                    .insert(inst_id, new_multiline_note_edit(&incoming));
                state.note_edit_synced_text.insert(inst_id, incoming);
            }
        }
    }
    state.note_edits.retain(|id, _| live_ids.contains(id));
    state
        .note_edit_synced_text
        .retain(|id, _| live_ids.contains(id));
    state
        .note_edit_pending_text
        .retain(|id, _| live_ids.contains(id));
    if let Some(foc) = state.focused_notepad_instance
        && !live_ids.contains(&foc)
    {
        state.focused_notepad_instance = None;
    }
}

/// Resolves the live sweep flag across all visible widget trees (`None` when no live clock).
pub(super) fn active_live_clock_sweep(s: &DesktopWidgetsState) -> Option<bool> {
    if !s.clock_live_enabled || s.aod_mode {
        return None;
    }
    let mut found = false;
    let mut sweep = false;
    for card in &s.cards {
        if let Some(entry) = card.active_entry()
            && let Some(tree) = &entry.tree
            && let Some(sw) = tree_live_clock_sweep(&tree.root)
        {
            found = true;
            sweep |= sw;
        }
    }
    found.then_some(sweep)
}

fn tree_live_clock_sweep(node: &KeyedWidgetNode) -> Option<bool> {
    match &node.node {
        WidgetNode::AnalogClock {
            live: true,
            show_seconds: true,
            sweep_seconds,
            ..
        } => Some(*sweep_seconds),
        WidgetNode::Column { children, .. }
        | WidgetNode::Row { children, .. }
        | WidgetNode::ZStack { children } => {
            let mut found = false;
            let mut sweep = false;
            for c in children {
                if let Some(sw) = tree_live_clock_sweep(c) {
                    found = true;
                    sweep |= sw;
                }
            }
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
    use shell_widget_ir::{
        KeyedWidgetNode, WidgetBackground, WidgetHealthState, WidgetNode, WidgetSize, WidgetTree,
    };

    use super::*;
    use crate::widget_renderer::{
        DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState, desktop_widgets_view,
    };

    fn make_notepad_card(inst_id: u64, text: &str) -> DesktopWidgetCardView {
        let tree = WidgetTree {
            manifest_id: "notes_quick".to_string(),
            size: WidgetSize::Medium,
            background: WidgetBackground::Gradient {
                from_rgb: [36, 36, 40],
                to_rgb: [27, 27, 31],
                angle_deg: 180.0,
            },
            next_refresh_secs: 300,
            smart_relevance_score: 0.8,
            skeleton_loading: false,
            root: KeyedWidgetNode::new(
                "pad",
                WidgetNode::NotePad {
                    text: text.to_string(),
                    placeholder: "placeholder".to_string(),
                    slot_id: "save_note".to_string(),
                    font_size_dip: 12.5,
                    min_height_dip: 96.0,
                    role: SemanticRole::Primary,
                    title: "快速备忘录".to_string(),
                    compact: false,
                    show_copy: !text.is_empty(),
                    show_clear: !text.is_empty(),
                    copied: false,
                    copy_token: Some(shell_widget_ir::CallbackToken::new(
                        inst_id,
                        1,
                        "note_copy",
                    )),
                    clear_token: Some(shell_widget_ir::CallbackToken::new(
                        inst_id,
                        1,
                        "note_clear",
                    )),
                },
            ),
        };
        DesktopWidgetCardView {
            card_id: 1,
            x_dip: 24.0,
            y_dip: 44.0,
            size: WidgetSize::Medium,
            mode_override: None,
            smart_rotate_enabled: false,
            active_index: 0,
            entries: vec![DesktopWidgetItemView {
                instance_id: inst_id,
                widget_id: "notes_quick".to_string(),
                display_name: "快速备忘录".to_string(),
                enabled: true,
                tree: Some(tree),
                health: WidgetHealthState::Ok { render_us: 10 },
                ui_issues: Vec::new(),
            }],
        }
    }

    #[test]
    fn window_blur_commits_ime_saves_text_and_ignores_stale_worker_echo() {
        let saved: Arc<Mutex<Vec<(u64, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let saved_cb = Arc::clone(&saved);
        let released: Arc<Mutex<u32>> = Arc::new(Mutex::new(0));
        let released_cb = Arc::clone(&released);

        let mut st = DesktopWidgetsState::new([0.0, 0.0, 800.0, 400.0], true, false);
        st.callbacks.on_note_text_change =
            Some(Arc::new(move |id, _slot, txt| saved_cb.lock().unwrap().push((id, txt))));
        st.callbacks.on_release_keyboard_focus =
            Some(Arc::new(move || *released_cb.lock().unwrap() += 1));
        st.sync_cards_preserving_motion(vec![make_notepad_card(10, "")]);

        let mut rt = Runtime::new(st, desktop_widgets_view, (800.0, 400.0), Env::new(true, 1.0));
        rt.window_focus(true);
        rt.frame(0.0);

        let (x, y) = rt.find("w10-pad-notepad-input").expect("notepad input box");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.state.focused_notepad_instance, Some(10));

        rt.ime(Ime::Commit("你好".into()));
        rt.ime(Ime::Preedit("shijie".into(), Some((6, 6)), Vec::new()));
        rt.frame(0.032);

        rt.window_focus(false);
        rt.frame(0.048);

        assert_eq!(rt.state.focused_notepad_instance, None);
        assert!(*released.lock().unwrap() >= 1);
        assert_eq!(
            rt.state.note_edits.get(&10).map(|e| e.text.as_str()),
            Some("你好shijie")
        );
        assert_eq!(saved.lock().unwrap().last().map(|p| p.1.as_str()), Some("你好shijie"));

        // A stale worker render carrying the pre-edit "" must not erase "你好shijie" while pending.
        rt.update(|s, _| s.sync_cards_preserving_motion(vec![make_notepad_card(10, "")]));
        assert_eq!(
            rt.state.note_edits.get(&10).map(|e| e.text.as_str()),
            Some("你好shijie")
        );

        // Once worker echoes the committed text, pending clears cleanly.
        rt.update(|s, _| s.sync_cards_preserving_motion(vec![make_notepad_card(10, "你好shijie")]));
        assert!(!rt.state.note_edit_pending_text.contains_key(&10));
    }
}
