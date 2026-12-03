//! macOS 27.0.2 Split View (`MacSplitView`) with full-bleed `Sidebars/BG` dual-blur leading pane,
//! opaque trailing content canvas, and draggable snap-to-collapse splitter (`interactions.md` §5.2).
//!
//! Aligned with Figma Track 1 `Sidebars/BG` (`4362:1751`), Track 5 `Save Dialog - Large`
//! (`174:9424`, `210pt` sidebar + `790pt` content), and Standard Window (`240pt` sidebar):
//! - Leading sidebar applies [`apply_sidebar_material_state`] (`r = 80 + 120` dual blur +
//!   `LUMINOSITY` + `#808080 SATURATION`, Active `#DAE6F2/#141517` vs Inactive `#EDF4FA/#131414`),
//!   automatically collapsing to a `>= 0.96` opaque matte under `theme.reduce_transparency`.
//! - Trailing content area fills with opaque `theme.window_bg()` (or custom background).
//! - Draggable splitter exposes [`Cursor::ResizeColumn`] across a `7.0pt` hit strip centered on
//!   the `1.0pt` hairline divider and integrates with [`SidebarSplitCollapseState`] (`min_width *
//!   0.55` snap-to-collapse + `SpringPreset::DEFAULT_SYSTEM` `0.45s` restore; snaps immediately
//!   under `theme.reduce_motion`).

use rune::{Color, Cursor, Drag, El, Phase, Spring, Tx, el, row};

pub use crate::chrome::sidebar::{SIDEBAR_COLLAPSE_THRESHOLD_RATIO, SidebarSplitCollapseState};
use crate::interaction::SpringPreset;
use crate::materials::apply_sidebar_material_state;
use crate::motion::MacMotion;
use crate::theme::MacTheme;
use crate::tokens::sizes::SIDEBAR_WIDTH_DIP;

/// Default leading sidebar width for standard macOS 27 Split View windows (`240.0 DIP`).
pub const SPLIT_VIEW_WINDOW_SIDEBAR_W_DIP: f32 = SIDEBAR_WIDTH_DIP;

/// Official leading sidebar width for macOS 27 `Save Dialog - Large` (`210.0 DIP`, `174:9424`).
pub const SPLIT_VIEW_SAVE_DIALOG_SIDEBAR_W_DIP: f32 = 210.0;

/// Default minimum draggable sidebar width (`160.0 DIP`) before snap-to-collapse triggers.
pub const SPLIT_VIEW_MIN_SIDEBAR_W_DIP: f32 = 160.0;

/// Default maximum draggable sidebar width (`360.0 DIP`).
pub const SPLIT_VIEW_MAX_SIDEBAR_W_DIP: f32 = 360.0;

/// Interactive hit-strip width (`7.0 DIP`) straddling the `1.0 DIP` split divider.
pub const SPLIT_VIEW_DIVIDER_HIT_W_DIP: f32 = 7.0;

/// Canonical macOS 27 Split View sidebar width presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum SplitViewPreset {
    /// Standard desktop application Split View (`240pt` sidebar, `160..=360pt` drag range).
    #[default]
    Window,
    /// `Save Dialog - Large` Split View (`210pt` sidebar, `150..=300pt` drag range).
    SaveDialog,
}

impl SplitViewPreset {
    /// Default expanded sidebar width in DIPs (`240.0` or `210.0`).
    #[inline]
    pub const fn default_sidebar_width(self) -> f32 {
        match self {
            Self::Window => SPLIT_VIEW_WINDOW_SIDEBAR_W_DIP,
            Self::SaveDialog => SPLIT_VIEW_SAVE_DIALOG_SIDEBAR_W_DIP,
        }
    }

    /// Minimum expanded sidebar width before snap-to-collapse (`160.0` or `150.0`).
    #[inline]
    pub const fn min_sidebar_width(self) -> f32 {
        match self {
            Self::Window => SPLIT_VIEW_MIN_SIDEBAR_W_DIP,
            Self::SaveDialog => 150.0,
        }
    }

    /// Maximum draggable sidebar width (`360.0` or `300.0`).
    #[inline]
    pub const fn max_sidebar_width(self) -> f32 {
        match self {
            Self::Window => SPLIT_VIEW_MAX_SIDEBAR_W_DIP,
            Self::SaveDialog => 300.0,
        }
    }

    /// Creates a [`SidebarSplitCollapseState`] pre-configured for this preset.
    #[inline]
    pub fn collapse_state(self) -> SidebarSplitCollapseState {
        SidebarSplitCollapseState::new(
            self.default_sidebar_width(),
            self.min_sidebar_width(),
            self.max_sidebar_width(),
        )
    }
}

/// Evaluates macOS 27 snap-to-collapse split drag clamping (`interactions.md` §5.2):
/// returns `(effective_width, should_collapse)`.
#[inline]
pub fn evaluate_split_drag_width(
    proposed_width: f32,
    min_width: f32,
    max_width: f32,
) -> (f32, bool) {
    let min_w = min_width.max(120.0);
    let max_w = max_width.max(min_w);
    if proposed_width < min_w * SIDEBAR_COLLAPSE_THRESHOLD_RATIO {
        (0.0, true)
    } else {
        (proposed_width.clamp(min_w, max_w), false)
    }
}

type SplitResizeHandler = Box<dyn Fn(f32, bool, &mut Tx)>;
type SplitDividerToggleHandler = Box<dyn Fn(&mut Tx)>;
type SplitBinder = Box<dyn FnOnce(El, f32, f32, f32) -> El>;

/// Full-bleed macOS 27 Split View (`Sidebars/BG` dual-blur leading pane + opaque content pane +
/// draggable snap-to-collapse splitter).
///
/// Outer elevation shadows should be applied on a parent wrapper rather than on `MacSplitView`
/// when `corner_radius > 0.0` so `.clip_rounded(...)` never shares an `El` with outer shadows.
pub struct MacSplitView {
    sidebar: Option<El>,
    content: Option<El>,
    sidebar_width: f32,
    min_sidebar_width: f32,
    max_sidebar_width: f32,
    collapsed: bool,
    window_active: bool,
    resizable: bool,
    show_divider: bool,
    corner_radius: f32,
    content_bg: Option<Color>,
    width: Option<f32>,
    height: Option<f32>,
    key: Option<String>,
    on_resize: Option<SplitResizeHandler>,
    on_toggle_collapse: Option<SplitDividerToggleHandler>,
    state_binder: Option<SplitBinder>,
}

impl Default for MacSplitView {
    fn default() -> Self {
        Self::new()
    }
}

impl MacSplitView {
    /// Creates a standard Window Split View (`240.0 DIP` dual-blur sidebar).
    pub fn new() -> Self {
        Self::with_preset(SplitViewPreset::Window)
    }

    /// Creates a Split View pre-configured for [`SplitViewPreset::Window`] (`240pt`) or
    /// [`SplitViewPreset::SaveDialog`] (`210pt`).
    pub fn with_preset(preset: SplitViewPreset) -> Self {
        Self {
            sidebar: None,
            content: None,
            sidebar_width: preset.default_sidebar_width(),
            min_sidebar_width: preset.min_sidebar_width(),
            max_sidebar_width: preset.max_sidebar_width(),
            collapsed: false,
            window_active: true,
            resizable: true,
            show_divider: true,
            corner_radius: 0.0,
            content_bg: None,
            width: None,
            height: None,
            key: None,
            on_resize: None,
            on_toggle_collapse: None,
            state_binder: None,
        }
    }

    /// Convenience constructor for `Save Dialog - Large` (`210pt` dual-blur sidebar).
    #[inline]
    pub fn save_dialog() -> Self {
        Self::with_preset(SplitViewPreset::SaveDialog)
    }

    /// Sets the leading sidebar child rendered inside the full-bleed `Sidebars/BG` pane.
    pub fn sidebar(mut self, sidebar: El) -> Self {
        self.sidebar = Some(sidebar);
        self
    }

    /// Sets the trailing content child rendered inside the opaque window-background pane.
    pub fn content(mut self, content: El) -> Self {
        self.content = Some(content);
        self
    }

    /// Overrides the sidebar width in DIPs.
    pub fn sidebar_width(mut self, width: f32) -> Self {
        self.sidebar_width = width.max(0.0);
        self
    }

    /// Sets the `[min, max]` draggable sidebar width constraints in DIPs.
    pub fn sidebar_bounds(mut self, min_width: f32, max_width: f32) -> Self {
        let min_w = min_width.max(120.0);
        self.min_sidebar_width = min_w;
        self.max_sidebar_width = max_width.max(min_w);
        self
    }

    /// Collapses or expands the leading sidebar pane.
    pub fn collapsed(mut self, collapsed: bool) -> Self {
        self.collapsed = collapsed;
        self
    }

    /// Synchronizes width and collapsed state directly from a [`SidebarSplitCollapseState`].
    pub fn collapse_state(mut self, state: &SidebarSplitCollapseState) -> Self {
        self.sidebar_width = state.current_width();
        self.collapsed = state.is_collapsed();
        self
    }

    /// Switches sidebar tint between Active (`#DAE6F2/#141517`) and Inactive (`#EDF4FA/#131414`).
    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    /// Enables or disables the draggable splitter hit target.
    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }

    /// Shows or hides the `1.0pt` vertical separator between sidebar and content.
    pub fn show_divider(mut self, show: bool) -> Self {
        self.show_divider = show;
        self
    }

    /// Optional continuous corner radius (`0.0` by default for edge-to-edge embedding inside an
    /// outer clipped window or sheet).
    pub fn corner_radius(mut self, radius: f32) -> Self {
        self.corner_radius = radius.max(0.0);
        self
    }

    /// Overrides the trailing content pane fill (defaults to opaque `theme.window_bg()`).
    pub fn content_bg(mut self, color: Color) -> Self {
        self.content_bg = Some(color);
        self
    }

    /// Fixes the Split View outer size in DIPs.
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = Some(width.max(120.0));
        self.height = Some(height.max(60.0));
        self
    }

    /// Assigns an explicit element key to the root container.
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Registers a splitter drag callback receiving `(proposed_width_dip, should_collapse, tx)`.
    ///
    /// Pass `proposed_width_dip` straight into [`SidebarSplitCollapseState::drag_to`] to get
    /// exact macOS `min_width * 0.55` snap-to-collapse + `DEFAULT_SYSTEM` spring restoration.
    pub fn on_resize(mut self, handler: impl Fn(f32, bool, &mut Tx) + 'static) -> Self {
        self.on_resize = Some(Box::new(handler));
        self
    }

    /// Registers a double-click callback on the divider (e.g. toggling sidebar collapse/reset).
    pub fn on_toggle_collapse(mut self, handler: impl Fn(&mut Tx) + 'static) -> Self {
        self.on_toggle_collapse = Some(Box::new(handler));
        self
    }

    /// Binds splitter dragging & double-click toggle directly to Rune state `S` (`El::on_drag`).
    ///
    /// `on_drag_width` receives `(state, proposed_width_dip, should_collapse, tx)`.
    pub fn on_resize_state<S: 'static>(
        mut self,
        on_drag_width: impl Fn(&mut S, f32, bool, &mut Tx) + 'static,
    ) -> Self {
        self.state_binder = Some(Box::new(
            move |splitter: El, start_w: f32, min_w: f32, max_w: f32| {
                splitter.on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| match d.phase {
                    Phase::Down => {
                        d.data = start_w;
                    }
                    Phase::Move => {
                        let proposed = d.data + d.dx;
                        let (_, should_collapse) = evaluate_split_drag_width(proposed, min_w, max_w);
                        tx.instant();
                        on_drag_width(s, proposed, should_collapse, tx);
                    }
                    Phase::Up => {
                        let proposed = if d.cancelled() {
                            d.data
                        } else {
                            d.data + d.dx
                        };
                        let (_, should_collapse) = evaluate_split_drag_width(proposed, min_w, max_w);
                        on_drag_width(s, proposed, should_collapse, tx);
                    }
                })
            },
        ));
        self
    }

    /// Builds the Split View element tree honoring `reduce_transparency` and `reduce_motion`.
    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let key_prefix = self
            .key
            .clone()
            .unwrap_or_else(|| "mac-split-view".to_string());
        let effective_sidebar_w = if self.collapsed {
            0.0
        } else {
            self.sidebar_width.max(0.0)
        };
        let split_spring = MacMotion::resolve(
            Spring::new(
                SpringPreset::DEFAULT_SYSTEM.response,
                1.0 - SpringPreset::DEFAULT_SYSTEM.damping_fraction,
            ),
            theme.reduce_motion,
        );

        let content_fill = self.content_bg.unwrap_or_else(|| theme.window_bg());

        // Leading full-bleed `Sidebars/BG` dual-blur pane (`r=80+120 + LUMINOSITY + SATURATION`).
        let mut sidebar_pane = el()
            .key(format!("{key_prefix}-sidebar"))
            .w(effective_sidebar_w)
            .h_full()
            .clip_rounded(0.0)
            .token_motion(split_spring);
        if effective_sidebar_w > 0.5 {
            sidebar_pane = apply_sidebar_material_state(sidebar_pane, theme, 0.0, self.window_active);
            if let Some(sb) = self.sidebar {
                sidebar_pane = sidebar_pane.child(sb);
            }
        }

        // Trailing opaque content pane (`theme.window_bg()`).
        let mut content_pane = el()
            .key(format!("{key_prefix}-content"))
            .grow(1.0)
            .h_full()
            .fill(content_fill)
            .clip_rounded(0.0);
        if let Some(body) = self.content {
            content_pane = content_pane.child(body);
        }

        let mut split_row = row()
            .key(format!("{key_prefix}-row"))
            .w_full()
            .h_full()
            .items_stretch()
            .gap(0.0)
            .child(sidebar_pane);

        // `1.0pt` vertical hairline separator between sidebar and content when expanded.
        if self.show_divider && effective_sidebar_w > 0.5 {
            let divider_color = if theme.high_contrast {
                palette.label_tertiary
            } else {
                palette.table_column_separator
            };
            let divider_line = el()
                .key(format!("{key_prefix}-divider-line"))
                .w(theme.hairline_dip())
                .h_full()
                .fill(divider_color)
                .a11y_hidden();
            split_row = split_row.child(divider_line);
        }

        split_row = split_row.child(content_pane);

        let mut root = el()
            .key(key_prefix.clone())
            .role("group")
            .child(split_row);
        if let Some(w) = self.width {
            root = root.w(w);
        } else {
            root = root.w_full();
        }
        if let Some(h) = self.height {
            root = root.h(h);
        } else {
            root = root.h_full();
        }

        // Interactive draggable splitter hit target straddling the sidebar/content seam.
        if self.resizable
            && (effective_sidebar_w > 0.5
                || self.on_resize.is_some()
                || self.state_binder.is_some())
        {
            let hit_w = SPLIT_VIEW_DIVIDER_HIT_W_DIP;
            let hit_x = (effective_sidebar_w - hit_w * 0.5).max(0.0);
            let start_w = effective_sidebar_w;
            let min_w = self.min_sidebar_width;
            let max_w = self.max_sidebar_width;
            let on_resize = self.on_resize;
            let on_toggle = self.on_toggle_collapse;

            let mut splitter = el()
                .key(format!("{key_prefix}-splitter"))
                .role("splitter")
                .pin(Some(hit_x), Some(0.0), None, Some(0.0))
                .w(hit_w)
                .hit()
                .cursor(Cursor::ResizeColumn)
                .hover(theme.accent_color().alpha(0.16));

            if let Some(bind_state) = self.state_binder {
                splitter = bind_state(splitter, start_w, min_w, max_w);
            } else if on_resize.is_some() || on_toggle.is_some() {
                splitter = splitter.on_drag_any(move |d: &mut Drag, tx: &mut Tx| match d.phase {
                    Phase::Down => {
                        d.data = start_w;
                        if d.clicks == 2
                            && let Some(ref toggle) = on_toggle
                        {
                            toggle(tx);
                        }
                    }
                    Phase::Move => {
                        let proposed = d.data + d.dx;
                        let (_, should_collapse) = evaluate_split_drag_width(proposed, min_w, max_w);
                        if let Some(ref cb) = on_resize {
                            tx.instant();
                            cb(proposed, should_collapse, tx);
                        }
                    }
                    Phase::Up => {
                        if d.clicks == 2 && d.dx.abs() < 4.0 {
                            return;
                        }
                        let proposed = if d.cancelled() {
                            d.data
                        } else {
                            d.data + d.dx
                        };
                        let (_, should_collapse) = evaluate_split_drag_width(proposed, min_w, max_w);
                        if let Some(ref cb) = on_resize {
                            cb(proposed, should_collapse, tx);
                        }
                    }
                });
            }

            root = root.child(splitter);
        }

        if self.corner_radius > 0.0 {
            root = root
                .radius(self.corner_radius)
                .continuous_corners()
                .clip_rounded(self.corner_radius);
        }

        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime, el};

    #[test]
    fn split_view_window_and_save_dialog_presets_match_official_widths() {
        let mut rt_win = Runtime::new(
            (),
            |_: &(), _: &mut Cx<()>| {
                let theme = MacTheme::light();
                MacSplitView::new()
                    .key("win-split")
                    .size(800.0, 480.0)
                    .sidebar(el().key("sb-inner").w_full().h_full())
                    .content(el().key("ct-inner").w_full().h_full())
                    .build(&theme)
            },
            (800.0, 480.0),
            Env::new(false, 1.0),
        );
        rt_win.frame(0.0);
        let (sb_rect, _) = rt_win.presented("win-split-sidebar").expect("window sidebar");
        let (ct_rect, _) = rt_win.presented("win-split-content").expect("window content");
        assert!((sb_rect[2] - 240.0).abs() <= 0.5);
        assert!((sb_rect[3] - 480.0).abs() <= 0.5);
        assert!(ct_rect[2] >= 558.0);

        let mut rt_save = Runtime::new(
            (),
            |_: &(), _: &mut Cx<()>| {
                let theme = MacTheme::light();
                MacSplitView::save_dialog()
                    .key("save-split")
                    .size(1000.0, 448.0)
                    .sidebar(el().key("sb-save").w_full().h_full())
                    .content(el().key("ct-save").w_full().h_full())
                    .build(&theme)
            },
            (1000.0, 448.0),
            Env::new(false, 1.0),
        );
        rt_save.frame(0.0);
        let (save_sb, _) = rt_save.presented("save-split-sidebar").expect("save sidebar");
        let (save_ct, _) = rt_save.presented("save-split-content").expect("save content");
        assert!((save_sb[2] - 210.0).abs() <= 0.5);
        assert!((save_sb[3] - 448.0).abs() <= 0.5);
        assert!((save_ct[2] - 789.0).abs() <= 1.5);
    }

    #[test]
    fn split_view_snap_to_collapse_threshold_and_restore() {
        let (w_below, collapsed_below) = evaluate_split_drag_width(87.0, 160.0, 360.0);
        assert!(collapsed_below);
        assert_eq!(w_below, 0.0);

        let (w_above, collapsed_above) = evaluate_split_drag_width(90.0, 160.0, 360.0);
        assert!(!collapsed_above);
        assert!((w_above - 160.0).abs() < 0.01);

        let mut state = SplitViewPreset::Window.collapse_state();
        assert!(!state.is_collapsed());
        assert!((state.current_width() - 240.0).abs() < 0.01);

        // Drag below `min_width * 0.55` (`160 * 0.55 = 88.0`) triggers collapse.
        state.drag_to(80.0, false);
        assert!(state.is_collapsed());
        for _ in 0..90 {
            state.step(1.0 / 60.0, false);
        }
        assert!(state.current_width() <= 0.5);

        // Toggle restores expanded width via `DEFAULT_SYSTEM` spring, or snaps under reduce_motion.
        state.toggle(true);
        assert!(!state.is_collapsed());
        assert!((state.current_width() - 240.0).abs() < 0.01);
    }

    #[test]
    fn split_view_collapsed_and_reduce_transparency_build_cleanly() {
        let mut state = SplitViewPreset::Window.collapse_state();
        state.toggle(true);
        assert!(state.is_collapsed());

        let mut rt = Runtime::new(
            state,
            |st: &SidebarSplitCollapseState, _: &mut Cx<SidebarSplitCollapseState>| {
                let mut theme = MacTheme::dark();
                theme.reduce_transparency = true;
                theme.reduce_motion = true;
                MacSplitView::new()
                    .key("collapsed-split")
                    .collapse_state(st)
                    .size(640.0, 320.0)
                    .sidebar(el().w_full().h_full())
                    .content(el().w_full().h_full())
                    .build(&theme)
            },
            (640.0, 320.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let (sb, _) = rt.presented("collapsed-split-sidebar").expect("collapsed sidebar");
        let (ct, _) = rt.presented("collapsed-split-content").expect("expanded content");
        assert!(sb[2] <= 0.5);
        assert!((ct[2] - 640.0).abs() <= 0.5);
    }
}
