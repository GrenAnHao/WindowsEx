//! `MacSearchField`: all four macOS search field styles with GPU caret and clear button.

use std::rc::Rc;

use rune::{Align, Color, El, Key, KeyEvent, TextEdit, Tx, el, icon, row, text_input};

use crate::icons::MacIcon;
use crate::materials::apply_liquid_glass_with_spec;
use crate::motion::MacMotion;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::glass::GlassTier;
use crate::tokens::sizes::{
    CAPSULE_RADIUS_DIP, ControlSize, FIELDS_INSET_LEFT, FIELDS_SEARCH_GLYPH_FONT_SIZE,
    FIELDS_SEARCH_GLYPH_LEADING, GLOBAL_HEIGHT,
};
use crate::tokens::typography::{
    normalize_placeholder_ellipsis, single_line_text_optical_top_pad_at_scale,
};

use crate::controls::{effective_state, resolved_theme};

use super::{
    CONTENT_AREA_SEARCH_RADIUS_DIP, CaretBlinkState, DIALOG_SEARCH_RADIUS_DIP, EditHook, EditLens,
    FocusActionChain, INPUT_FOCUS_SPRING, INPUT_HOVER_SPRING, KeyActionChain,
    SIDEBAR_SEARCH_GLYPH_DIP, SIDEBAR_SEARCH_HEIGHT_DIP, SIDEBAR_SEARCH_INSET_X_DIP,
    SIDEBAR_SEARCH_RADIUS_DIP, SearchFieldStyle, TxActionChain, attach_edit_hooks,
    build_editor_layer, caret_accent_blue, field_placeholder_color, field_surface, field_text_ink,
    field_text_style, wire_caret_blink_lens,
};
struct SearchMetrics {
    h: f32,
    radius: f32,
    glyph_sz: f32,
    glyph_leading: f32,
    inset_l: f32,
    inset_r: f32,
    gap: f32,
    style: rune::TextStyle,
    optical_top_pad: f32,
}

fn resolve_search_metrics(field: &MacSearchField, theme: &MacTheme) -> SearchMetrics {
    let sz = theme.control_size;
    let is_toolbar = field.style == SearchFieldStyle::ToolbarPill;
    let is_sidebar = field.style == SearchFieldStyle::Sidebar;
    let h = field.height.unwrap_or_else(|| {
        if is_sidebar {
            SIDEBAR_SEARCH_HEIGHT_DIP
        } else {
            GLOBAL_HEIGHT.for_size(sz)
        }
    });
    let radius = field.corner_radius.unwrap_or_else(|| match field.style {
        SearchFieldStyle::ToolbarPill => CAPSULE_RADIUS_DIP,
        SearchFieldStyle::ContentAreaPill => CONTENT_AREA_SEARCH_RADIUS_DIP,
        SearchFieldStyle::DialogRoundedRect => DIALOG_SEARCH_RADIUS_DIP.min(h * 0.5),
        SearchFieldStyle::Sidebar => SIDEBAR_SEARCH_RADIUS_DIP.min(h * 0.5),
    });
    let glyph_sz = if is_sidebar {
        SIDEBAR_SEARCH_GLYPH_DIP.min(h - 4.0)
    } else {
        FIELDS_SEARCH_GLYPH_FONT_SIZE.for_size(sz).min(h - 4.0)
    };
    let glyph_leading = FIELDS_SEARCH_GLYPH_LEADING.for_size(sz).min(h);
    let (inset_l, inset_r, gap) = if is_sidebar {
        (SIDEBAR_SEARCH_INSET_X_DIP, SIDEBAR_SEARCH_INSET_X_DIP, 6.0)
    } else if is_toolbar {
        match sz {
            ControlSize::ExtraLarge => (10.0, 10.0, 6.0),
            ControlSize::Mini => (6.0, 6.0, 4.0),
            _ => (SIDEBAR_SEARCH_INSET_X_DIP, SIDEBAR_SEARCH_INSET_X_DIP, 5.0),
        }
    } else {
        let side_in = if sz == ControlSize::Mini {
            FIELDS_INSET_LEFT.for_size(sz)
        } else {
            FIELDS_INSET_LEFT.for_size(sz).max(SIDEBAR_SEARCH_INSET_X_DIP)
        };
        (side_in, side_in, 5.0)
    };
    let text_sz = if is_sidebar { ControlSize::Medium } else { sz };
    let style = field_text_style(text_sz);
    let optical_top_pad =
        single_line_text_optical_top_pad_at_scale(h, style, theme.safe_dpi_scale());
    SearchMetrics {
        h,
        radius,
        glyph_sz,
        glyph_leading,
        inset_l,
        inset_r,
        gap,
        style,
        optical_top_pad,
    }
}

fn build_magnifier_slot(
    style: SearchFieldStyle,
    metrics: &SearchMetrics,
    color: Color,
) -> (El, f32) {
    let is_sidebar = style == SearchFieldStyle::Sidebar;
    let is_toolbar = style == SearchFieldStyle::ToolbarPill;
    let mag_box_w = if is_sidebar { 14.0 } else { 15.0_f32.min(metrics.h) };
    let mag_box_h = if is_toolbar || is_sidebar {
        16.0_f32.min(metrics.h)
    } else {
        metrics.glyph_leading
    };
    let slot = el()
        .key("magnifier-slot")
        .size(mag_box_w, mag_box_h)
        .center()
        .child(
            icon(&MacIcon::SEARCH, metrics.glyph_sz)
                .key("magnifier")
                .color(color)
                .a11y_hidden(),
        )
        .a11y_hidden();
    (slot, mag_box_w)
}

fn build_search_clear_button(
    h: f32,
    glyph_leading: f32,
    clear_color: Color,
    enabled: bool,
    clear_acts: TxActionChain,
    theme: &MacTheme,
) -> El {
    let clr_slot_w = 16.0_f32.min(h);
    let clr_slot_h = glyph_leading.min(h);
    let clr_glyph_sz = (glyph_leading + 1.0).min(h - 2.0);
    let clr_anim = MacMotion::resolve_anim(INPUT_FOCUS_SPRING, theme.reduce_motion);
    let clr_transition = if theme.reduce_motion {
        rune::Transition::opacity()
    } else {
        rune::Transition::scale(0.84)
    };
    let clr = el()
        .key("clear")
        .role("button")
        .label(theme.tr("Clear search", "清除搜索"))
        .size(clr_slot_w, clr_slot_h)
        .center()
        .radius(CAPSULE_RADIUS_DIP)
        .focusable(false)
        .disabled(!enabled)
        .transition(clr_transition)
        .transition_motion(clr_anim, clr_anim)
        .child(
            icon(&MacIcon::XMARK_CIRCLE_FILL, clr_glyph_sz)
                .color(clear_color)
                .a11y_hidden(),
        );
    if enabled && !clear_acts.is_empty() {
        clear_acts.apply(clr, true)
    } else {
        clr
    }
}

/// Official macOS 27.0.2 search field covering all 4 styles:
/// - [`SearchFieldStyle::ToolbarPill`] (`r = 1000` capsule + `Active=False` Vibrant downgrade)
/// - [`SearchFieldStyle::ContentAreaPill`] (`r = 100` pill)
/// - [`SearchFieldStyle::DialogRoundedRect`] (`r = 8.0` rounded-rect)
/// - [`SearchFieldStyle::Sidebar`] (`h = 28.0 DIP`, `r = 8.0 DIP` superellipse, `8.0 DIP` leading
///   inset with `13.0 DIP` vector magnifying glass)
///
/// Includes dual-stage `Escape` (1st clears text preserving focus; 2nd blurs), focus-preserving
/// circular `(×)` clear button (`MacIcon::XMARK_CIRCLE_FILL`), 3-state smoked high-contrast Liquid
/// Glass surface, and native GPU `#007AFF` breathing caret.
pub struct MacSearchField {
    edit: TextEdit,
    placeholder: String,
    label: Option<String>,
    style: SearchFieldStyle,
    width: Option<f32>,
    height: Option<f32>,
    corner_radius: Option<f32>,
    always_show_clear: bool,
    size: Option<ControlSize>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
    caret_blink: Option<CaretBlinkState>,
    caret_elapsed_secs: Option<f32>,
    hooks: Vec<EditHook>,
    change_acts: TxActionChain,
    selection_acts: TxActionChain,
    submit_acts: TxActionChain,
    focus_acts: FocusActionChain,
    key_acts: KeyActionChain,
    clear_acts: TxActionChain,
}

impl MacSearchField {
    pub fn new(edit: &TextEdit) -> Self {
        Self {
            edit: edit.clone(),
            placeholder: "Search".to_owned(),
            label: None,
            style: SearchFieldStyle::ToolbarPill,
            width: Some(200.0),
            height: None,
            corner_radius: None,
            always_show_clear: false,
            size: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
            caret_blink: None,
            caret_elapsed_secs: None,
            hooks: Vec::new(),
            change_acts: TxActionChain::default(),
            selection_acts: TxActionChain::default(),
            submit_acts: TxActionChain::default(),
            focus_acts: FocusActionChain::default(),
            key_acts: KeyActionChain::default(),
            clear_acts: TxActionChain::default(),
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn field_style(mut self, style: SearchFieldStyle) -> Self {
        self.style = style;
        self
    }

    pub fn width(mut self, width: Option<f32>) -> Self {
        self.width = width.map(|w| w.max(80.0));
        self
    }

    /// Explicit height override in DIPs (e.g. `28.0` for Sidebar SearchField).
    pub fn height(mut self, height_dip: f32) -> Self {
        if height_dip.is_finite() && height_dip >= 16.0 {
            self.height = Some(height_dip);
        }
        self
    }

    /// Explicit continuous corner radius override in DIPs (e.g. `8.0` squircle).
    pub fn corner_radius(mut self, radius_dip: f32) -> Self {
        if radius_dip.is_finite() && radius_dip >= 0.0 {
            self.corner_radius = Some(radius_dip);
        }
        self
    }

    pub fn always_show_clear(mut self, always: bool) -> Self {
        self.always_show_clear = always;
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(self, _context: SurfaceContext) -> Self {
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Controls `Active=True` (3-state smoked glass + focus ring) vs `Active=False` (flat Vibrant
    /// `GlassTier::SmallInactive` downgrade, hidden focus ring & caret) on [`SearchFieldStyle::ToolbarPill`].
    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Binds a [`CaretBlinkState`] driving `500 ms` solid hold and `1000 ms` cosine breathing.
    pub fn caret_blink(mut self, blink: &CaretBlinkState) -> Self {
        self.caret_blink = Some(*blink);
        self
    }

    /// Overrides the caret elapsed time `dt` (seconds) deterministically for unit tests & `--snap`.
    pub fn caret_elapsed_secs(mut self, dt_secs: f32) -> Self {
        self.caret_elapsed_secs = Some(dt_secs);
        self
    }

    /// Auto-updates a [`CaretBlinkState`] (`last_edit_ts`) on key input, delete, arrow move,
    /// click focus, or clear `(×)` press.
    pub fn on_caret_blink<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut CaretBlinkState + 'static,
    ) -> Self {
        wire_caret_blink_lens(
            Rc::new(lens),
            &mut self.change_acts,
            &mut self.selection_acts,
            &mut self.key_acts,
            &mut self.focus_acts,
            Some(&mut self.clear_acts),
        );
        self
    }

    pub fn on_edit<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    ) -> Self {
        let lens: EditLens<S> = Rc::new(lens);
        let lens_edit = Rc::clone(&lens);
        let lens_esc = Rc::clone(&lens);
        self.hooks
            .push(Box::new(move |e: El| e.on_edit(move |s: &mut S| lens_edit(s))));
        // Dual-stage `Escape` (`interactions.md` §3.2):
        // Stage 1: non-empty -> clear text while keeping input focused & caret active.
        // Stage 2: already empty -> release focus via `tx.blur()`.
        self.key_acts.push_fallback(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Escape {
                let ed = lens_esc(s);
                if !ed.text.is_empty() {
                    ed.clear();
                    ed.focused = true;
                    tx.instant();
                } else {
                    ed.focused = false;
                    tx.blur();
                }
                return true;
            }
            false
        });
        // Clicking circular `(×)` clear button ALWAYS empties text in one click while KEEPING
        // keyboard focus and the `#007AFF` caret active inside the field (even when `on_clear`
        // is also chained!).
        self.clear_acts.push_press(true, move |s: &mut S, tx: &mut Tx| {
            let ed = lens(s);
            ed.clear();
            ed.focused = true;
            tx.instant();
        });
        self
    }

    pub fn on_change<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.change_acts.push_input_change(f);
        self
    }

    pub fn on_submit<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.submit_acts.push_submit(f);
        self
    }

    pub fn on_blur<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(move |s: &mut S, focused: bool, tx: &mut Tx| {
            if !focused {
                f(s, tx);
            }
        });
        self
    }

    pub fn on_focus<S: 'static>(mut self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(f);
        self
    }

    pub fn on_key<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    ) -> Self {
        self.key_acts.push_handler(f);
        self
    }

    pub fn on_clear<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.clear_acts.push_press(false, f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let is_toolbar = self.style == SearchFieldStyle::ToolbarPill;
        let eff_ctx = if is_toolbar {
            SurfaceContext::OverGlass
        } else {
            SurfaceContext::ContentArea
        };
        let eff_theme = resolved_theme(theme, self.size, Some(eff_ctx));
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let metrics = resolve_search_metrics(&self, &eff_theme);
        let placeholder_text = normalize_placeholder_ellipsis(&self.placeholder);

        let ink = if is_toolbar && !self.window_active {
            palette.label_vibrant_tertiary
        } else {
            field_text_ink(&eff_theme, enabled)
        };
        let placeholder_color = if is_toolbar && !self.window_active {
            palette.label_vibrant_tertiary
        } else {
            field_placeholder_color(&eff_theme, enabled)
        };
        let magnifier_color = if !enabled || (is_toolbar && !self.window_active) {
            palette.label_tertiary
        } else {
            palette.label_secondary
        };
        let clear_color = if enabled {
            palette.label_secondary
        } else {
            palette.label_quaternary
        };

        let field_focused = enabled
            && (!is_toolbar || self.window_active)
            && (eff_state == ControlState::Focus || self.edit.focused);
        let has_range_selection = self.edit.anchor != self.edit.focus && !self.edit.is_composing();
        let show_caret = field_focused && !has_range_selection;
        let sel_bg = caret_accent_blue(0.30);

        let a11y_name = self
            .label
            .clone()
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| placeholder_text.clone());

        let mut editor = text_input(&self.edit, metrics.style)
            .single_line()
            .role("searchbox")
            .key("input")
            .label(a11y_name)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(metrics.h)
            .pt(metrics.optical_top_pad)
            .align_y(Align::Start)
            .color(ink)
            .placeholder(placeholder_text, placeholder_color)
            .placeholder_font(metrics.style)
            .caret(Color::TRANSPARENT, sel_bg)
            .disabled(!enabled);

        editor = attach_edit_hooks(editor, self.hooks, !enabled);
        editor = self.change_acts.apply(editor, enabled);
        editor = self.selection_acts.apply(editor, enabled);
        editor = self.submit_acts.apply(editor, enabled);
        editor = self.focus_acts.apply(editor, enabled);
        editor = self.key_acts.apply(editor, enabled);

        let (magnifier, mag_box_w) = build_magnifier_slot(self.style, &metrics, magnifier_color);
        let show_clear = self.always_show_clear || !self.edit.text.is_empty();
        let clr_reserve_w = if show_clear {
            16.0_f32.min(metrics.h) + metrics.gap
        } else {
            0.0
        };
        let avail_text_w = self.width.map(|w| {
            (w - metrics.inset_l - metrics.inset_r - mag_box_w - metrics.gap - clr_reserve_w)
                .max(16.0)
        });

        let value_row = build_editor_layer(
            editor,
            &self.edit,
            metrics.style,
            metrics.h,
            avail_text_w,
            show_caret,
            &eff_theme,
            self.caret_blink,
            self.caret_elapsed_secs,
        );

        let mut box_row = row()
            .role("textbox")
            .h(metrics.h)
            .pl(metrics.inset_l)
            .pr(metrics.inset_r)
            .gap(metrics.gap)
            .center_y()
            .child(magnifier)
            .child(value_row);

        if let Some(k) = self.key {
            box_row = box_row.key(k);
        }
        box_row = match self.width {
            Some(w) => box_row.w(w),
            None => box_row.w_full(),
        };

        if show_clear {
            box_row = box_row.child(build_search_clear_button(
                metrics.h,
                metrics.glyph_leading,
                clear_color,
                enabled,
                self.clear_acts,
                &eff_theme,
            ));
        }

        if is_toolbar && !self.window_active {
            let exit_motion =
                MacMotion::resolve_opacity(INPUT_HOVER_SPRING, eff_theme.reduce_motion);
            return apply_liquid_glass_with_spec(
                box_row.token_motion(exit_motion),
                &eff_theme,
                GlassTier::SmallInactive,
                metrics.radius,
                None,
                1.0,
            );
        }

        field_surface(
            box_row,
            metrics.radius,
            eff_state,
            false,
            self.edit.focused && enabled,
            &eff_theme,
        )
    }
}
