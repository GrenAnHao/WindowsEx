//! `Alt + Space` macOS-style Spotlight Search overlay UI (`680 DIP` wide) with zero outer
//! HWND shadow clipping and full `zh-CN` / `en-US` localization.

use std::sync::Arc;

use macos_kit::icons::MacIcon;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use rune::{
    Anim, Color, Cx, El, Icon, Key, KeyEvent, Live, Pixels, SurfaceFit, TextEdit, Tx, col, el,
    icon, row, spacer, text, text_input,
};

use crate::colors::{
    FloatingElevation, GlassMaterialVariant, accent_blue_for, apply_floating_elevation_shadow,
    apply_glass_surface, apply_popover_dual_hairline_bezel_with_accessibility, fallback_monogram,
    fallback_tile_gradient, fg_muted, fg_primary, fg_secondary, popover_hover_fill,
    popover_separator,
};
use crate::i18n::UiLocale;
use crate::motion::{PANEL_POP_INITIAL_SCALE, SPRING_PANEL_POP, ShellMotionProfile};
use crate::motion_config::MotionConfig;
use crate::state::load_straight_rgba;
pub use crate::tokens::{
    POPOVER_SOFT_CLIP_BOTTOM_DIP, POPOVER_SOFT_CLIP_EDGE_DIP, SPOTLIGHT_CALC_ROW_HEIGHT_DIP,
    SPOTLIGHT_CORNER_RADIUS_DIP, SPOTLIGHT_ICON_RADIUS_DIP, SPOTLIGHT_ICON_SIZE_DIP,
    SPOTLIGHT_LIST_PADDING_DIP, SPOTLIGHT_MAX_VISIBLE_RESULTS, SPOTLIGHT_RESULT_ROW_HEIGHT_DIP,
    SPOTLIGHT_RESULT_ROW_RADIUS_DIP, SPOTLIGHT_RESULTS_ROW_GAP_DIP, SPOTLIGHT_SEARCH_FONT_SIZE_DIP,
    SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_TOP_RATIO, SPOTLIGHT_WIDTH_DIP,
};

static CALC_ICON: Icon = Icon {
    name: "spotlight-calc",
    view: 18.0,
    body: r#"<rect x="3" y="2.2" width="12" height="13.6" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.4"/><rect x="5.4" y="4.8" width="7.2" height="2.4" rx="0.8" fill="currentColor" opacity="0.85"/><circle cx="6.4" cy="10.2" r="0.9" fill="currentColor"/><circle cx="9" cy="10.2" r="0.9" fill="currentColor"/><circle cx="11.6" cy="10.2" r="0.9" fill="currentColor"/><circle cx="6.4" cy="13" r="0.9" fill="currentColor"/><circle cx="9" cy="13" r="0.9" fill="currentColor"/><circle cx="11.6" cy="13" r="0.9" fill="currentColor"/>"#,
};

/// One ranked Spotlight search result row.
#[derive(Clone)]
pub struct SpotlightResultItem {
    pub id: String,
    pub title: String,
    /// Muted category or subtitle label (e.g. `"应用程序"` / `"Application"`).
    pub subtitle: String,
    pub icon: Pixels,
    pub has_icon: bool,
}

impl SpotlightResultItem {
    /// Creates a result entry with a stylized fallback icon tile.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        subtitle: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            icon: Pixels::new(),
            has_icon: false,
        }
    }

    /// Creates a result entry with straight-alpha sRGB RGBA8 icon pixels loaded into [`Pixels`].
    pub fn with_straight_rgba(
        id: impl Into<String>,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Self {
        let mut item = Self::new(id, title, subtitle);
        item.set_straight_rgba(width, height, rgba);
        item
    }

    /// Loads straight-alpha sRGB RGBA8 pixels into this result's [`Pixels`] handle.
    pub fn set_straight_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if load_straight_rgba(&self.icon, width, height, rgba) {
            self.has_icon = true;
        }
    }
}

/// Callback receiving a string payload (query text, result id, or calculator value).
pub type SpotlightStringCallback = Arc<dyn Fn(&str) + Send + Sync>;
/// Synchronous query callback returning `(ranked_results, optional_calculator_value)` inline on the UI thread.
pub type SpotlightSyncQueryCallback =
    Arc<dyn Fn(&str) -> (Vec<SpotlightResultItem>, Option<String>) + Send + Sync>;
/// Zero-argument Spotlight callback (e.g., dismiss).
pub type SpotlightSimpleCallback = Arc<dyn Fn() + Send + Sync>;

/// Action callbacks fired by [`spotlight_view`].
#[derive(Clone, Default)]
pub struct SpotlightCallbacks {
    /// Fired whenever the search query text changes.
    pub on_query_change: Option<SpotlightStringCallback>,
    /// Optional synchronous query callback updating `results` and `calculator_result` immediately
    /// on input change before an immediate `Enter` submit can read stale state.
    pub on_query_change_sync: Option<SpotlightSyncQueryCallback>,
    /// Fired with the activated result's `id` on `Enter` or row click.
    pub on_activate_result: Option<SpotlightStringCallback>,
    /// Fired with the formatted calculator value when copying the calculator banner (click or
    /// `Enter` when calculator is active and no app result overrides it).
    pub on_copy_calculator: Option<SpotlightStringCallback>,
    /// Fired when `Escape` is pressed to close Spotlight.
    pub on_dismiss: Option<SpotlightSimpleCallback>,
}

/// Active keyboard focus target inside Spotlight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotlightFocus {
    /// Calculator result banner is focused (`Enter` copies result, `Down` moves into app list).
    Calculator,
    /// Ranked application/file result row `index` is focused.
    Result(usize),
}

impl Default for SpotlightFocus {
    fn default() -> Self {
        Self::Result(0)
    }
}

/// Complete state owned by the `SpotlightWindow` Rune surface.
pub struct SpotlightState {
    pub query: TextEdit,
    pub calculator_result: Option<String>,
    pub results: Vec<SpotlightResultItem>,
    pub selected_index: usize,
    pub focus: SpotlightFocus,
    pub dark: bool,
    pub is_open: bool,
    pub reduce_motion: bool,
    pub reduce_transparency: bool,
    pub motion_config: MotionConfig,
    pub locale: UiLocale,
    pub shadow_margin_dip: f32,
    pub callbacks: SpotlightCallbacks,
    pub(crate) open_generation: u64,
    pub(crate) enter_scale: Live<f32>,
    pub(crate) enter_opacity: Live<f32>,
}

impl Default for SpotlightState {
    fn default() -> Self {
        Self::new(SpotlightCallbacks::default())
    }
}

impl SpotlightState {
    /// Creates a fresh `SpotlightState` with an already-focused empty search field.
    pub fn new(callbacks: SpotlightCallbacks) -> Self {
        let mut query = TextEdit::new("");
        query.focused = true;
        Self {
            query,
            calculator_result: None,
            results: Vec::new(),
            selected_index: 0,
            focus: SpotlightFocus::Result(0),
            dark: true,
            is_open: true,
            reduce_motion: false,
            reduce_transparency: false,
            motion_config: MotionConfig::default(),
            locale: UiLocale::default(),
            shadow_margin_dip: 0.0,
            callbacks,
            open_generation: 0,
            enter_scale: Live::new(1.0),
            enter_opacity: Live::new(1.0),
        }
    }

    /// Sets the uniform transparent shadow margin (DIPs) surrounding the rendered card.
    pub fn set_shadow_margin_dip(&mut self, margin_dip: f32) {
        self.shadow_margin_dip = margin_dip.max(0.0);
    }

    /// Returns the unpadded inner Spotlight card size in DIPs.
    pub fn card_size_dip(&self) -> (f32, f32) {
        (SPOTLIGHT_WIDTH_DIP, self.height_dip())
    }

    /// Returns the full window size (including transparent outer shadow margin) in DIPs.
    pub fn window_size_dip(&self) -> (f32, f32) {
        let (w, h) = self.card_size_dip();
        let m = self.shadow_margin_dip.max(0.0);
        (w + 2.0 * m, h + 2.0 * m)
    }

    /// Updates the active [`UiLocale`] for Spotlight placeholder and hint labels.
    pub fn set_locale(&mut self, locale: UiLocale) {
        self.locale = locale;
    }

    /// Updates `reduce_motion` and snaps any spatial scale to `1.0` when enabled.
    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        self.reduce_motion = reduce_motion;
        if reduce_motion {
            self.enter_scale.snap(1.0);
        }
    }

    /// Updates `reduce_transparency` (Windows Transparency Effects Off / High Contrast).
    pub fn set_reduce_transparency(&mut self, reduce_transparency: bool) {
        self.reduce_transparency = reduce_transparency;
    }

    /// Updates the 3-tier [`MotionConfig`] controlling Reduce Motion fade timing.
    pub fn set_motion_config(&mut self, cfg: MotionConfig) {
        self.motion_config = cfg;
    }

    /// Returns the current search query string.
    pub fn query_text(&self) -> &str {
        &self.query.text
    }

    /// Programmatically replaces the query text and keeps the search field focused.
    pub fn set_query(&mut self, value: impl Into<String>) {
        self.query.replace_text(value);
        self.query.focused = true;
        self.selected_index = 0;
        self.focus = SpotlightFocus::Result(0);
    }

    fn dispatch_query_change(&mut self) {
        if let Some(cb) = self.callbacks.on_query_change_sync.clone() {
            let (items, calc) = cb(&self.query.text);
            self.set_results(items, calc);
        } else if let Some(cb) = &self.callbacks.on_query_change {
            cb(&self.query.text);
        }
    }

    /// Clears the search query, results, and calculator banner while keeping the input focused
    /// and dispatching query update callbacks.
    pub fn clear_query(&mut self) {
        self.query.clear();
        self.query.focused = true;
        self.calculator_result = None;
        self.results.clear();
        self.selected_index = 0;
        self.focus = SpotlightFocus::Result(0);
        self.dispatch_query_change();
    }

    /// Resets query, selection, focus, bumps `open_generation` so `spotlight-card-{gen}` always
    /// remounts cleanly across `release_gpu_when_closed` reopens, and arms entrance `SPRING_PANEL_POP`.
    pub fn reset_for_open(&mut self) {
        self.query.clear();
        self.query.focused = true;
        self.calculator_result = None;
        self.results.clear();
        self.selected_index = 0;
        self.focus = SpotlightFocus::Result(0);
        self.is_open = true;
        self.open_generation = self.open_generation.wrapping_add(1);
        let init_scale = if self.reduce_motion {
            1.0
        } else {
            PANEL_POP_INITIAL_SCALE
        };
        self.enter_scale.snap(init_scale);
        self.enter_opacity.snap(0.0);
    }

    /// Clears transient query/results and marks Spotlight closed without bumping `open_generation`.
    pub fn close(&mut self) {
        self.query.clear();
        self.calculator_result = None;
        self.results.clear();
        self.selected_index = 0;
        self.focus = SpotlightFocus::Result(0);
        self.is_open = false;
        self.enter_scale.snap(if self.reduce_motion {
            1.0
        } else {
            PANEL_POP_INITIAL_SCALE
        });
        self.enter_opacity.snap(0.0);
    }

    /// Immediately settles entrance scale/opacity for deterministic headless snapshots.
    pub fn snap_open_settled(&mut self) {
        self.is_open = true;
        self.enter_scale.snap(1.0);
        self.enter_opacity.snap(1.0);
    }

    /// Replaces ranked results and optional live calculator value.
    ///
    /// When a calculator expression matches (`calculator_result.is_some()`), default keyboard focus
    /// locks onto the calculator banner (`SpotlightFocus::Calculator`) so `Enter` copies immediately
    /// and `Down` steps into the ranked application list.
    pub fn set_results(
        &mut self,
        results: Vec<SpotlightResultItem>,
        calculator_result: Option<String>,
    ) {
        self.results = results;
        self.calculator_result = calculator_result;
        let visible = self.visible_result_count();
        if visible == 0 {
            self.selected_index = 0;
        } else if self.selected_index >= visible {
            self.selected_index = visible - 1;
        }
        if self.calculator_result.is_some() {
            self.focus = SpotlightFocus::Calculator;
        } else {
            self.focus = SpotlightFocus::Result(self.selected_index);
        }
    }

    /// Number of visible ranked results (`<= SPOTLIGHT_MAX_VISIBLE_RESULTS`).
    pub fn visible_result_count(&self) -> usize {
        self.results.len().min(SPOTLIGHT_MAX_VISIBLE_RESULTS)
    }

    /// Moves focus down: from Calculator into `Result(0)`, or advancing within ranked results.
    pub fn select_next(&mut self) {
        let n = self.visible_result_count();
        if self.focus == SpotlightFocus::Calculator {
            if n > 0 {
                self.selected_index = 0;
                self.focus = SpotlightFocus::Result(0);
            }
            return;
        }
        if n > 0 {
            self.selected_index = (self.selected_index + 1) % n;
            self.focus = SpotlightFocus::Result(self.selected_index);
        }
    }

    /// Moves focus up: from `Result(0)` back to Calculator when present, or wrapping within results.
    pub fn select_prev(&mut self) {
        let n = self.visible_result_count();
        if matches!(self.focus, SpotlightFocus::Result(0)) && self.calculator_result.is_some() {
            self.focus = SpotlightFocus::Calculator;
            return;
        }
        if self.focus == SpotlightFocus::Calculator {
            if n > 0 {
                self.selected_index = n - 1;
                self.focus = SpotlightFocus::Result(self.selected_index);
            }
            return;
        }
        if n > 0 {
            self.selected_index = (self.selected_index + n - 1) % n;
            self.focus = SpotlightFocus::Result(self.selected_index);
        }
    }

    /// Activates the focused target: copies calculator result when `SpotlightFocus::Calculator`,
    /// or launches/activates the selected ranked result when `SpotlightFocus::Result(_)`.
    pub fn activate_selected(&self) {
        if self.focus == SpotlightFocus::Calculator
            && let Some(calc) = &self.calculator_result
            && let Some(cb) = &self.callbacks.on_copy_calculator
        {
            cb(calc);
            return;
        }
        let visible = self.visible_result_count();
        if visible > 0
            && let Some(item) = self.results.get(self.selected_index)
        {
            if let Some(cb) = &self.callbacks.on_activate_result {
                cb(&item.id);
            }
            return;
        }
        if let Some(calc) = &self.calculator_result
            && let Some(cb) = &self.callbacks.on_copy_calculator
        {
            cb(calc);
        }
    }

    /// Computes the exact required window height in DIPs for this state.
    pub fn height_dip(&self) -> f32 {
        compute_spotlight_height_dip(self)
    }
}

/// Pure helper computing the exact logical height (in DIPs) for [`SpotlightState`] so
/// `shell-app` resizes `SpotlightWindow` and its `HostBackdrop` clip cleanly.
pub fn compute_spotlight_height_dip(state: &SpotlightState) -> f32 {
    // 2 DIPs for the 1px top/bottom card border.
    let mut height = SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0;

    if state.calculator_result.is_some() {
        height += 1.0 + SPOTLIGHT_CALC_ROW_HEIGHT_DIP;
    }

    let visible = state.results.len().min(SPOTLIGHT_MAX_VISIBLE_RESULTS);
    if visible > 0 {
        height += 1.0
            + SPOTLIGHT_LIST_PADDING_DIP * 2.0
            + visible as f32 * SPOTLIGHT_RESULT_ROW_HEIGHT_DIP
            + (visible.saturating_sub(1)) as f32 * SPOTLIGHT_RESULTS_ROW_GAP_DIP;
    }

    height
}

/// Declarative Rune view for the `680 DIP` macOS-style Spotlight Search overlay.
#[allow(clippy::too_many_lines)]
pub fn spotlight_view(s: &SpotlightState, cx: &mut Cx<SpotlightState>) -> El {
    let dark = s.dark;
    let scale = cx.env().scale.max(0.5);
    let strings = s.locale.strings();
    let primary = fg_primary(dark);
    let secondary = fg_secondary(dark);
    let muted = fg_muted(dark);
    let sep = popover_separator(dark);
    let highlight_bg = popover_hover_fill(dark);
    let caret_blue = accent_blue_for(dark);

    let field = text_input(&s.query, MacTypography::style(MacTextRole::Title1, false))
        .key("spotlight-input")
        .label(strings.spotlight_label)
        .single_line()
        .grow(1.0)
        .color(primary)
        .caret(caret_blue, caret_blue.alpha(0.32))
        .placeholder(strings.spotlight_placeholder, muted)
        .on_edit(|state: &mut SpotlightState| &mut state.query)
        .on_input_key(|state: &mut SpotlightState, ev: &KeyEvent, _tx: &mut Tx| match ev.key {
            Key::Down => {
                state.select_next();
                true
            }
            Key::Up => {
                state.select_prev();
                true
            }
            Key::Escape => {
                if let Some(cb) = &state.callbacks.on_dismiss {
                    cb();
                }
                true
            }
            _ => false,
        })
        .on_input_change(|state: &mut SpotlightState, _tx: &mut Tx| {
            state.selected_index = 0;
            state.dispatch_query_change();
        })
        .on_submit(|state: &mut SpotlightState, _tx: &mut Tx| {
            state.activate_selected();
        });

    let mut search_row = row()
        .key("spotlight-search-row")
        .w_full()
        .h(SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP)
        .px(18.0)
        .gap(12.0)
        .center_y()
        .child(icon(&MacIcon::SEARCH, 18.0).color(secondary))
        .child(field);

    if !s.query.text.is_empty() {
        search_row = search_row.child(
            row()
                .key("spotlight-clear-btn")
                .role("button")
                .label("Clear")
                .size(22.0, 22.0)
                .center()
                .radius(11.0)
                .hover(highlight_bg)
                .hit()
                .on_press(|state: &mut SpotlightState| {
                    state.clear_query();
                })
                .child(icon(&MacIcon::XMARK_CIRCLE_FILL, 15.0).color(muted)),
        );
    }

    let motion_profile = ShellMotionProfile::from_config(&s.motion_config, s.reduce_motion);
    let scale_spring = motion_profile.spring_or_instant(SPRING_PANEL_POP);
    let opacity_spring = motion_profile.opacity_spring(SPRING_PANEL_POP);

    let margin = s.shadow_margin_dip.max(0.0);
    let mut card_shell = apply_glass_surface(
        col().key(format!("spotlight-card-{}", s.open_generation))
            .radius(SPOTLIGHT_CORNER_RADIUS_DIP)
            .continuous_corners(),
        GlassMaterialVariant::Spotlight,
        dark,
        s.reduce_transparency,
    );
    card_shell = if margin > 0.0 {
        let (cw, ch) = s.card_size_dip();
        apply_floating_elevation_shadow(card_shell.size(cw, ch), FloatingElevation::Panel, dark)
    } else {
        card_shell.w_full().h_full()
    };

    let card = apply_popover_dual_hairline_bezel_with_accessibility(
        card_shell,
        scale,
        dark,
        s.reduce_transparency,
    )
    .origin(0.5, 0.0)
    .live_scale(s.enter_scale.smooth(scale_spring))
    .live_opacity(s.enter_opacity.smooth(opacity_spring))
    .on_mount(|state: &mut SpotlightState, _tx: &mut Tx| {
        if state.is_open {
            state.enter_scale.set(1.0);
            state.enter_opacity.set(1.0);
        }
    });

    let mut content_col = col()
        .w_full()
        .h_full()
        .radius(SPOTLIGHT_CORNER_RADIUS_DIP)
        .continuous_corners()
        .clip_rounded(SPOTLIGHT_CORNER_RADIUS_DIP)
        .child(search_row);

    // Optional live Calculator result banner (`= 576` + localized copy hint).
    if let Some(calc_val) = &s.calculator_result {
        let calc_focused = s.focus == SpotlightFocus::Calculator;
        let calc_copy = calc_val.clone();
        let calc_row = row()
            .key("spotlight-calc-row")
            .role("button")
            .label(format!("{} {calc_val}", strings.spotlight_kind_calculator))
            .w_full()
            .h_full()
            .px(12.0)
            .gap(10.0)
            .center_y()
            .radius(SPOTLIGHT_RESULT_ROW_RADIUS_DIP)
            .continuous_corners()
            .fill(caret_blue.alpha(if calc_focused { 0.24 } else { 0.12 }))
            .border(
                1.0,
                if calc_focused {
                    caret_blue.alpha(0.38)
                } else {
                    Color::TRANSPARENT
                },
            )
            .hover(if calc_focused {
                Color::TRANSPARENT
            } else {
                caret_blue.alpha(0.16)
            })
            .on_hover(|state: &mut SpotlightState| {
                state.focus = SpotlightFocus::Calculator;
            })
            .on_press(move |state: &mut SpotlightState| {
                state.focus = SpotlightFocus::Calculator;
                state.query.focused = true;
                if let Some(cb) = &state.callbacks.on_copy_calculator {
                    cb(&calc_copy);
                }
            })
            .child(
                el().size(28.0, 28.0)
                    .center()
                    .radius(7.0)
                    .continuous_corners()
                    .fill(caret_blue.alpha(0.32))
                    .child(icon(&CALC_ICON, 16.0).color(Color::WHITE.alpha(0.95))),
            )
            .child(
                text(format!("= {calc_val}"))
                    .key("spotlight-calc-value")
                    .font(MacTypography::tabular_nums(MacTypography::single_line(
                        MacTextRole::Title2,
                        true,
                    )))
                    .color(primary),
            )
            .child(spacer())
            .child(
                row()
                    .h(22.0)
                    .px(8.0)
                    .center()
                    .radius(5.0)
                    .fill(Color::WHITE.alpha(0.10))
                    .child(
                        text(strings.spotlight_copy_hint)
                            .font(MacTypography::single_line(MacTextRole::Subheadline, true))
                            .color(secondary),
                    ),
            );
        let calc_slot = el()
            .w_full()
            .h(SPOTLIGHT_CALC_ROW_HEIGHT_DIP)
            .px(SPOTLIGHT_LIST_PADDING_DIP)
            .py(4.0)
            .hover_motion_within(Anim::INSTANT, Anim::INSTANT)
            .child(calc_row);
        content_col = content_col
            .child(el().w_full().h(1.0).fill(sep))
            .child(calc_slot);
    }

    // Ranked results list (up to 8 visible rows, each 36 DIPs tall, 6 DIP pad + 10 DIP row radius).
    let visible = s.visible_result_count();
    if visible > 0 {
        let mut results_col = col()
            .key("spotlight-results")
            .w_full()
            .px(SPOTLIGHT_LIST_PADDING_DIP)
            .py(SPOTLIGHT_LIST_PADDING_DIP)
            .gap(SPOTLIGHT_RESULTS_ROW_GAP_DIP)
            .hover_motion_within(Anim::INSTANT, Anim::INSTANT);

        for (idx, item) in s.results.iter().take(visible).enumerate() {
            let selected = s.focus == SpotlightFocus::Result(idx);
            let item_id = item.id.clone();

            let icon_tile = if item.has_icon {
                el().size(SPOTLIGHT_ICON_SIZE_DIP, SPOTLIGHT_ICON_SIZE_DIP)
                    .radius(SPOTLIGHT_ICON_RADIUS_DIP)
                    .continuous_corners()
                    .pixels_fit(&item.icon, SurfaceFit::Fit)
            } else {
                let (top, bottom) = fallback_tile_gradient(&item.id);
                let letter = fallback_monogram(&item.title, &item.id);
                el().size(SPOTLIGHT_ICON_SIZE_DIP, SPOTLIGHT_ICON_SIZE_DIP)
                    .center()
                    .radius(SPOTLIGHT_ICON_RADIUS_DIP)
                    .continuous_corners()
                    .gradient(top, bottom)
                    .border(1.0, Color::WHITE.alpha(0.18))
                    .child(
                        text(letter)
                            .font(MacTypography::single_line(MacTextRole::Callout, true))
                            .color(Color::WHITE.alpha(0.95)),
                    )
            };

            let row_el = row()
                .key(format!("spotlight-result-{idx}"))
                .role("option")
                .label(item.title.clone())
                .w_full()
                .h(SPOTLIGHT_RESULT_ROW_HEIGHT_DIP)
                .px(10.0)
                .gap(10.0)
                .center_y()
                .radius(SPOTLIGHT_RESULT_ROW_RADIUS_DIP)
                .continuous_corners()
                .fill(if selected {
                    highlight_bg
                } else {
                    Color::TRANSPARENT
                })
                .hover(if selected {
                    Color::TRANSPARENT
                } else {
                    highlight_bg
                })
                .on_hover(move |state: &mut SpotlightState| {
                    state.selected_index = idx;
                    state.focus = SpotlightFocus::Result(idx);
                })
                .on_press(move |state: &mut SpotlightState| {
                    state.selected_index = idx;
                    state.focus = SpotlightFocus::Result(idx);
                    if let Some(cb) = &state.callbacks.on_activate_result {
                        cb(&item_id);
                    }
                })
                .child(icon_tile)
                .child(
                    text(item.title.as_str())
                        .font(MacTypography::single_line(MacTextRole::Body, selected))
                        .color(primary)
                        .truncate()
                        .shrink(),
                )
                .child(spacer())
                .child(
                    text(item.subtitle.as_str())
                        .font(MacTypography::single_line(MacTextRole::Callout, false))
                        .color(if selected {
                            secondary
                        } else {
                            muted
                        }),
                );

            results_col = results_col.child(row_el);
        }

        content_col = content_col
            .child(el().w_full().h(1.0).fill(sep))
            .child(results_col);
    }

    let card = card.child(content_col);

    let root = el()
        .key("spotlight-root")
        .w_full()
        .h_full()
        .focusable(true)
        .no_focus_ring()
        .on_key_preview(|state: &mut SpotlightState, ev: &KeyEvent, _tx: &mut Tx| match ev.key {
            Key::Escape => {
                if let Some(cb) = &state.callbacks.on_dismiss {
                    cb();
                }
                true
            }
            Key::Down if !state.query.focused => {
                state.select_next();
                true
            }
            Key::Up if !state.query.focused => {
                state.select_prev();
                true
            }
            Key::Enter if !state.query.focused => {
                state.activate_selected();
                true
            }
            _ => false,
        });

    if margin > 0.0 {
        let outer_pad = 1.0_f32.min(margin);
        let inner_pad = (margin - outer_pad).max(0.0);
        let shadow_clip = el()
            .key("spotlight-shadow-clip")
            .w_full()
            .h_full()
            .clip_fade(
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_EDGE_DIP,
                POPOVER_SOFT_CLIP_BOTTOM_DIP,
            )
            .padding(inner_pad)
            .child(card);
        root.padding(outer_pad).child(shadow_clip)
    } else {
        root.child(card)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn spotlight_calculator_focus_priority_and_keyboard_navigation() {
        let copied = Arc::new(Mutex::new(Vec::<String>::new()));
        let activated = Arc::new(Mutex::new(Vec::<String>::new()));
        let copied_cb = Arc::clone(&copied);
        let activated_cb = Arc::clone(&activated);

        let mut st = SpotlightState::new(SpotlightCallbacks {
            on_copy_calculator: Some(Arc::new(move |val| {
                copied_cb.lock().unwrap().push(val.to_string());
            })),
            on_activate_result: Some(Arc::new(move |id| {
                activated_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        });

        st.set_results(
            vec![SpotlightResultItem::new("calc", "Calculator", "Application")],
            Some("576".to_string()),
        );
        assert_eq!(st.focus, SpotlightFocus::Calculator);

        // Enter when calculator matches copies directly.
        st.activate_selected();
        assert_eq!(copied.lock().unwrap().as_slice(), &["576"]);
        assert!(activated.lock().unwrap().is_empty());

        // Down switches into application result list; Enter activates result.
        st.select_next();
        assert_eq!(st.focus, SpotlightFocus::Result(0));
        st.activate_selected();
        assert_eq!(activated.lock().unwrap().as_slice(), &["calc"]);

        // Up from Result(0) returns to Calculator banner.
        st.select_prev();
        assert_eq!(st.focus, SpotlightFocus::Calculator);
    }

    #[test]
    fn spotlight_reopen_after_close_remounts_card_and_restores_full_opacity() {
        use rune::{Env, MotionElement, Runtime};

        fn card_opacity_and_scale(rt: &Runtime<SpotlightState>, generation: u64) -> (f32, f32) {
            let expected_key = format!("spotlight-card-{generation}");
            let mut elems = Vec::<MotionElement>::new();
            rt.motion_elements(&mut elems);
            let card = elems
                .iter()
                .find(|e| {
                    rt.element_path(e.id)
                        .and_then(|(_, key)| key)
                        .is_some_and(|k| k == expected_key)
                })
                .unwrap_or_else(|| panic!("expected mounted element '{expected_key}'"));
            (card.opacity, card.scale)
        }

        // 1. Cold-start first open (`reset_for_open()` queued before Frame 1, `dt = 0.0`).
        let mut st = SpotlightState::new(SpotlightCallbacks::default());
        st.reset_for_open();
        let gen1 = st.open_generation;
        assert!(gen1 > 0);
        let mut rt = Runtime::new(
            st,
            spotlight_view,
            (SPOTLIGHT_WIDTH_DIP, 320.0),
            Env::new(true, 1.0),
        );
        let _ = rt.frame(0.0);
        for _ in 0..45 {
            rt.frame(1.0 / 60.0);
        }
        let (op1, sc1) = card_opacity_and_scale(&rt, gen1);
        assert!(
            op1 >= 0.99 && sc1 >= 0.99,
            "Open #1 rendered card must reach full opacity & scale, got opacity={op1} scale={sc1}"
        );

        // 2. Close -> Reopen under `release_gpu_when_closed` (`rt.settle_all()` before Frame 1,
        //    no intermediate frame drawn while closed).
        rt.update(|s, _| s.close());
        rt.update(|s, _| s.reset_for_open());
        let gen2 = rt.state.open_generation;
        assert_eq!(gen2, gen1.wrapping_add(1));
        rt.settle_all();
        rt.frame(0.0);
        for _ in 0..45 {
            rt.frame(1.0 / 60.0);
        }
        let (op2, sc2) = card_opacity_and_scale(&rt, gen2);
        assert!(
            op2 >= 0.99 && sc2 >= 0.99,
            "Open #2 (settled reopen) rendered card must reach full opacity & scale, got opacity={op2} scale={sc2}"
        );

        // 3. Close -> Reopen under Reduce Motion (no spatial scale pop, full opacity reached).
        rt.update(|s, _| s.close());
        rt.update(|s, _| {
            s.set_reduce_motion(true);
            s.reset_for_open();
        });
        let gen3 = rt.state.open_generation;
        assert_eq!(gen3, gen2.wrapping_add(1));
        rt.frame(0.0);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let (op3, sc3) = card_opacity_and_scale(&rt, gen3);
        assert!(
            op3 >= 0.99 && (sc3 - 1.0).abs() < 0.001,
            "Open #3 (reduce_motion) must reach opacity=1.0 with scale=1.0, got opacity={op3} scale={sc3}"
        );
    }

    #[test]
    fn spotlight_trailing_clear_button_visibility_and_click_resets_query() {
        use rune::{Env, Runtime};

        let queries = Arc::new(Mutex::new(Vec::<String>::new()));
        let q_cb = Arc::clone(&queries);
        let mut st = SpotlightState::new(SpotlightCallbacks {
            on_query_change: Some(Arc::new(move |q| {
                q_cb.lock().unwrap().push(q.to_string());
            })),
            ..Default::default()
        });
        st.snap_open_settled();

        let mut rt = Runtime::new(
            st,
            spotlight_view,
            (SPOTLIGHT_WIDTH_DIP, 240.0),
            Env::new(true, 1.5),
        );
        rt.frame(0.0);
        assert!(
            rt.find("spotlight-clear-btn").is_none(),
            "clear button must stay hidden while query is empty"
        );

        rt.update(|s, _| {
            s.set_query("24 * 24");
            s.set_results(
                vec![SpotlightResultItem::new("calc", "Calculator", "App")],
                Some("576".to_string()),
            );
        });
        rt.frame(1.0 / 60.0);
        let (cx, cy) = rt
            .find("spotlight-clear-btn")
            .expect("clear button visible when query non-empty");
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1.0 / 60.0);

        assert!(rt.state.query_text().is_empty());
        assert!(rt.state.query.focused);
        assert!(rt.state.results.is_empty());
        assert!(rt.state.calculator_result.is_none());
        assert_eq!(queries.lock().unwrap().as_slice(), &[""]);
        assert!(rt.find("spotlight-clear-btn").is_none());
    }

    #[test]
    fn spotlight_sync_query_change_updates_results_before_immediate_enter() {
        let activated = Arc::new(Mutex::new(Vec::<String>::new()));
        let act_cb = Arc::clone(&activated);

        let mut st = SpotlightState::new(SpotlightCallbacks {
            on_query_change_sync: Some(Arc::new(|q| {
                let items = match q {
                    "term" => vec![SpotlightResultItem::new("app:terminal", "Terminal", "App")],
                    _ => vec![SpotlightResultItem::new("win:old", "Old Window", "Open Window")],
                };
                (items, None)
            })),
            on_activate_result: Some(Arc::new(move |id| {
                act_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        });
        st.set_results(
            vec![SpotlightResultItem::new("win:old", "Old Window", "Open Window")],
            None,
        );
        st.query.replace_text("term");
        st.selected_index = 0;
        st.dispatch_query_change();
        st.activate_selected();

        assert_eq!(activated.lock().unwrap().as_slice(), &["app:terminal"]);
    }
}
