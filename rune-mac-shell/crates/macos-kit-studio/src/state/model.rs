use macos_kit::chrome::{SidebarPresentationMode, SidebarRowDensity};
use macos_kit::containers::{
    MacScrollState, SidebarSplitCollapseState, SortDirection, SplitViewPreset,
};
use macos_kit::controls::{CaretBlinkState, CheckState, SegmentedStyle};
use macos_kit::motion::AnalyticSpring1D;
use macos_kit::overlay_host::{
    AnchorRegistry, FocusManager, MenuInstanceState, NotificationLane, SaveDialogInstanceState,
    SystemHudSlot, WidgetId,
};
use macos_kit::overlays::{
    AlertLayout, DockPreviewState, MenuBarHeightMode, MenuBarPolarity, MenuBarPolarityState,
    MenuConfirmFlashState, PopoverArrowAlignment, PopoverEdge, SaveDialogSize, SheetMotionState,
    TooltipWarmupPool,
};
use macos_kit::{
    ControlSize, GlassBackdropMode, MacAccent, MacTheme, OpticalComponentKind, OpticalTuningHandle,
    ScrollEdgeStyle,
};
use rune::{Color, TextEdit};
use shell_ui::optical_lab::{
    ComponentTuningSpec, DualSpringOscilloscope, FreeLensJelly2D, LabBackdropKind, LabParamId,
    LabSpecimenKind, PopoverArrowAlign, PopoverArrowSide, ShaderDebugView,
};

use super::types::{
    CompareMode, OverlayKind, StudioBackdrop, StudioHudPayload, StudioNotificationPayload,
    StudioPageId, ThemeToggleTransition,
};

/// Complete mutable state of `macos-kit-studio`.
pub struct StudioState {
    // Global workbench controls
    pub active_page: StudioPageId,
    pub compare_mode: CompareMode,
    pub onion_opacity: f32,
    pub active_bench_idx: usize,
    pub bench_segmented_style: SegmentedStyle,
    pub bench_sliders_full: bool,
    pub bench_live_switch: bool,
    pub bench_live_slider: f32,
    pub bench_live_slider_ticked: f32,
    pub bench_live_seg: usize,
    pub search_edit: TextEdit,
    pub backdrop: StudioBackdrop,
    pub theme: MacTheme,
    /// Two-phase `80ms + 80ms` (`160ms`) Sun/Moon polarity transition for `"tb-theme-toggle"`.
    pub theme_toggle_transition: ThemeToggleTransition,
    pub window_active: bool,
    pub window_width: f32,
    pub window_height: f32,
    pub inspector_open: bool,
    pub inspector_user_override: Option<bool>,
    pub time_scale: f32,
    pub option_alt_held: bool,
    pub stage_scroll: MacScrollState,
    /// Real-time window-coordinate anchor registry for trigger buttons & popovers.
    pub anchors: AnchorRegistry,
    /// Global single-owner focus coordinator across inputs, sidebar search, dialogs & lists.
    pub focus: FocusManager,
    /// Shared macOS 27 breathing insertion caret clock (`0.5s` solid hold -> `1.0s` cosine breath).
    pub caret_blink: CaretBlinkState,
    /// Tracks whether the focused text caret was still inside the `0.5s` solid typing window on
    /// the last poll so we commit exactly once when transitioning into smooth `Cycle` breathing.
    pub(super) caret_was_solid: bool,
    /// Remaining route-switch cut ticks (`2 -> 1 -> 0`) keeping `studio-stage` under
    /// `El::instant_changes()` during the exact route-switch commit (0 ms hard cut) while letting
    /// the left sidebar active selection pill and subsequent in-page springs animate smoothly.
    pub route_cut_frames: u8,
    /// Monotonic optical backdrop cache invalidation epoch bumped on every route switch.
    pub backdrop_invalidation_epoch: u64,

    // Overview & Foundations
    pub overview_switch: bool,
    pub overview_slider: f32,
    pub overview_seg: usize,
    pub foundations_ic_diff: bool,
    pub selected_icon_idx: usize,
    pub selected_pointer_idx: usize,

    // Buttons page
    pub button_clicks: u32,
    pub last_button_role: String,
    pub toggle_btn_on: bool,
    pub arrow_step: i32,

    // Toggles page
    pub switch_wifi: bool,
    pub switch_bluetooth: bool,
    pub switch_lens_preview: bool,
    pub checkbox_state: CheckState,
    pub checkbox_secondary: CheckState,
    pub radio_selected: usize,

    // Sliders & Dials page
    pub slider_continuous: f32,
    pub slider_continuous_dragging: bool,
    pub slider_ticked: f32,
    pub slider_ticked_dragging: bool,
    pub slider_center: f32,
    pub slider_center_dragging: bool,
    pub slider_center_ticked: f32,
    pub slider_center_ticked_dragging: bool,
    pub dial_angle: f32,

    // Inputs & Steppers page
    pub seg_selected: usize,
    pub seg_action_last: String,
    pub demo_rest_edit: TextEdit,
    pub demo_hover_edit: TextEdit,
    pub demo_solid_edit: TextEdit,
    pub demo_breath_edit: TextEdit,
    pub text_edit: TextEdit,
    pub text_invalid: bool,
    pub secure_edit: TextEdit,
    pub secure_revealed: bool,
    pub search_content_edit: TextEdit,
    pub search_demo_edit: TextEdit,
    pub search_dialog_edit: TextEdit,
    pub combo_edit: TextEdit,
    pub combo_open: bool,
    pub popup_selected: usize,
    pub popup_open: bool,
    pub popup_chevron_selected: usize,
    pub popup_chevron_open: bool,
    pub pulldown_open: bool,
    pub pulldown_last: String,
    pub stepper_no_field: f64,
    pub stepper_inside: f64,
    pub stepper_outside: f64,
    pub well_color: Color,
    pub well_open: bool,
    pub well_wheel_active: bool,
    pub image_well_targeted: bool,

    // Progress & Badges page
    pub progress_value: f32,
    pub progress_auto: bool,
    pub disclosure_open: bool,
    pub disclosure_glass_open: bool,
    pub tag_selected: usize,
    pub removable_tags: Vec<String>,

    // Containers & Chrome page
    pub container_chrome_tab: usize,
    pub container_sidebar_mode: SidebarPresentationMode,
    pub container_sidebar_density: SidebarRowDensity,
    pub container_sidebar_edge: ScrollEdgeStyle,
    pub container_sidebar_collapsed: bool,
    pub container_sidebar_folder_open: bool,
    pub container_sidebar_selected: usize,
    pub container_util_tab: usize,
    pub container_form_wifi: bool,
    pub container_form_notifications: bool,
    pub container_table_sort_col: String,
    pub container_table_sort_dir: SortDirection,
    pub container_table_selected: usize,
    pub container_list_selected: usize,
    pub container_outline_src_open: bool,
    pub container_outline_crates_open: bool,
    pub container_outline_selected: String,
    pub container_scroll_edge: ScrollEdgeStyle,
    pub container_scroll_state: MacScrollState,
    pub container_split_state: SidebarSplitCollapseState,

    // Overlays page (strictly per-WidgetId isolated states)
    pub active_overlay: OverlayKind,
    pub overlay_menu_checked: bool,
    pub overlay_menu_last_action: String,
    pub overlay_menu_flash: Option<MenuConfirmFlashState>,
    pub overlay_menu_alt_override: bool,
    pub popup_menu: MenuInstanceState,
    pub inline_menu: MenuInstanceState,
    pub modal_save_dialog: SaveDialogInstanceState,
    pub inline_save_dialog: SaveDialogInstanceState,
    pub overlay_popover_edge: PopoverEdge,
    pub overlay_popover_align: PopoverArrowAlignment,
    pub overlay_popover_true_tone: bool,
    pub overlay_popover_auto_bright: bool,
    pub overlay_alert_layout: AlertLayout,
    pub overlay_alert_scrim: bool,
    pub overlay_save_size: SaveDialogSize,
    pub overlay_sheet_motion: SheetMotionState,
    pub overlay_sheet_include_variants: bool,
    pub tooltip_pool: TooltipWarmupPool,
    pub tooltip_hovered: bool,
    pub tooltip_demo_open: bool,
    pub overlay_notif_stacked: bool,
    pub overlay_notif_thumbnail: bool,
    pub overlay_hud_level: u8,
    pub overlay_hud_muted: bool,
    pub overlay_hud_brightness: bool,
    /// Channel A: physically isolated top-right notification stack inside `TopmostFloatingLayer`.
    pub notification_lane: NotificationLane<StudioNotificationPayload>,
    /// Channel B: physically isolated bottom-center system HUD slot inside `TopmostFloatingLayer`.
    pub system_hud_slot: SystemHudSlot<StudioHudPayload>,

    // Motion Lab / Optical & Physics Lab page
    pub motion_spring_duration: f32,
    pub motion_spring_zeta: f32,
    pub motion_bento_active: usize,
    pub motion_target_flipped: bool,
    pub motion_spring_probe: AnalyticSpring1D,
    pub motion_switch_on: bool,
    pub motion_switch_lens: bool,
    pub motion_slider_val: f32,
    pub motion_slider_dragging: bool,
    pub motion_popover_open: bool,
    pub motion_popover_edge: PopoverEdge,
    pub motion_menubar_height: MenuBarHeightMode,
    pub motion_menubar_polarity: MenuBarPolarityState,
    pub motion_dock: DockPreviewState,

    // Optical & Physics Lab (2-Pass wgpu Snell refraction + 4x Nearest Loupe + 120Hz Oscilloscope)
    pub optical_bank: OpticalTuningHandle,
    pub lab_specs_by_kind: [ComponentTuningSpec; OpticalComponentKind::COUNT],
    pub lab_specimen: LabSpecimenKind,
    pub lab_backdrop: LabBackdropKind,
    pub lab_backdrop_menu_open: bool,
    pub lab_debug_view: ShaderDebugView,
    pub lab_spec: ComponentTuningSpec,
    pub lab_osc: DualSpringOscilloscope,
    pub lab_jelly: FreeLensJelly2D,
    pub lab_popover_side: PopoverArrowSide,
    pub lab_popover_align: PopoverArrowAlign,
    pub lab_free_lens_offset: [f32; 2],
    pub lab_loupe_focus: Option<[f32; 2]>,
    pub lab_dragging: bool,
    pub lab_drag_start_pos: f32,
    pub lab_drag_start_offset: [f32; 2],
    pub lab_rack_scroll: MacScrollState,
    pub lab_drawer_open: [bool; 3],
    pub lab_last_param_click: Option<(LabParamId, f64)>,
    pub lab_toast: Option<(String, f64)>,

    // Real Interactive Specimen States (1x Live Stage)
    pub lab_switch_on: bool,
    pub lab_slider_val: f32,
    pub lab_slider_dragging: bool,
    pub lab_center_slider_val: f32,
    pub lab_center_slider_dragging: bool,
    pub lab_segmented_idx: usize,
    pub lab_search_edit: TextEdit,
    pub lab_search_submitted: Option<String>,
    pub lab_input_edit: TextEdit,
    pub lab_input_submitted: Option<String>,
    pub lab_button_clicks: u32,
    pub lab_popover_true_tone: bool,
    pub lab_popover_exposure: f32,
    pub lab_player_playing: bool,
    pub lab_player_track_idx: usize,
    pub lab_player_progress: f32,
    pub lab_click_pulse_rem_s: f32,
    pub lab_free_lens_last_drag: Option<(f64, f32, f32)>,
    pub lab_free_lens_drag_vel: [f32; 2],

    // Monotonic poll clocks
    pub last_poll_secs: Option<f64>,
    pub scaled_clock_secs: f64,
    pub wall_clock_secs: f64,
}

impl Default for StudioState {
    fn default() -> Self {
        Self::new()
    }
}

fn default_demo_edits() -> (TextEdit, TextEdit) {
    let mut demo_solid_edit = TextEdit::new("Tahoe 2026 液态");
    demo_solid_edit.set_caret(demo_solid_edit.text.len());
    let mut demo_breath_edit = TextEdit::new("Liquid Glass");
    demo_breath_edit.set_caret(demo_breath_edit.text.len());
    (demo_solid_edit, demo_breath_edit)
}

fn default_sheet_motion() -> SheetMotionState {
    let mut sheet_motion = SheetMotionState::new(true, 12.0);
    sheet_motion.set_open(true, true);
    sheet_motion
}

fn default_removable_tags() -> Vec<String> {
    vec![
        "SwiftUI".to_owned(),
        "Liquid Glass".to_owned(),
        "Tahoe 27.0.2".to_owned(),
        "Zero Win32".to_owned(),
    ]
}

fn default_overlay_menus() -> (MenuInstanceState, MenuInstanceState) {
    (
        MenuInstanceState::new(WidgetId::new("ov-popup-menu"), false).with_checked("liquid-refraction"),
        MenuInstanceState::new(WidgetId::new("ov-inline-menu"), true).with_checked("liquid-refraction"),
    )
}

fn default_save_dialogs() -> (SaveDialogInstanceState, SaveDialogInstanceState) {
    (
        SaveDialogInstanceState::new(WidgetId::new("modal-save-dialog"), "Tahoe-27.tokens.json", "Liquid Glass"),
        SaveDialogInstanceState::new(WidgetId::new("inline-save-dialog"), "Tahoe-27.tokens.json", "Liquid Glass"),
    )
}

fn default_optical_lab_setup() -> (
    OpticalTuningHandle,
    [ComponentTuningSpec; OpticalComponentKind::COUNT],
    ComponentTuningSpec,
) {
    let optical_bank = OpticalTuningHandle::new();
    let lab_specs_by_kind = OpticalComponentKind::ALL
        .map(|k| ComponentTuningSpec::official_preset(k, ControlSize::Medium));
    let lab_spec =
        ComponentTuningSpec::official_preset(LabSpecimenKind::Switch, ControlSize::Medium);
    (optical_bank, lab_specs_by_kind, lab_spec)
}

impl StudioState {
    /// Constructs a rich initial workbench state ready for immediate interaction or `--snap`.
    pub fn new() -> Self {
        let (optical_bank, lab_specs_by_kind, lab_spec) = default_optical_lab_setup();
        let theme = MacTheme::dark()
            .with_dpi_scale(1.5)
            .with_backdrop_mode(GlassBackdropMode::InWindowBlur)
            .with_optical_profile(optical_bank.id());
        let (demo_solid_edit, demo_breath_edit) = default_demo_edits();
        let (popup_menu, inline_menu) = default_overlay_menus();
        let (modal_save_dialog, inline_save_dialog) = default_save_dialogs();
        Self {
            active_page: StudioPageId::Overview, compare_mode: CompareMode::SideBySide,
            onion_opacity: 0.50, active_bench_idx: 0, bench_segmented_style: SegmentedStyle::Accent,
            bench_sliders_full: false, bench_live_switch: true, bench_live_slider: 0.68,
            bench_live_slider_ticked: 0.72, bench_live_seg: 1, search_edit: TextEdit::new(""),
            backdrop: StudioBackdrop::VividTahoeWallpaper, theme,
            theme_toggle_transition: ThemeToggleTransition::idle(), window_active: true,
            window_width: 1440.0, window_height: 900.0, inspector_open: false,
            inspector_user_override: None, time_scale: 1.0, option_alt_held: false,
            stage_scroll: MacScrollState::new(), anchors: AnchorRegistry::new(),
            focus: FocusManager::new(), caret_blink: CaretBlinkState::new(), caret_was_solid: true,
            route_cut_frames: 0, backdrop_invalidation_epoch: 0,
            overview_switch: true, overview_slider: 0.68, overview_seg: 1,
            foundations_ic_diff: true, selected_icon_idx: 0, selected_pointer_idx: 0,
            button_clicks: 0, last_button_role: "None".to_owned(), toggle_btn_on: true, arrow_step: 1,
            switch_wifi: true, switch_bluetooth: false, switch_lens_preview: true,
            checkbox_state: CheckState::Checked, checkbox_secondary: CheckState::Mixed, radio_selected: 0,
            slider_continuous: 0.62, slider_continuous_dragging: false,
            slider_ticked: 3.0, slider_ticked_dragging: false,
            slider_center: 0.35, slider_center_dragging: false,
            slider_center_ticked: -0.33, slider_center_ticked_dragging: false,
            dial_angle: 135.0,
            seg_selected: 1, seg_action_last: "Ready".to_owned(),
            demo_rest_edit: TextEdit::new("Project Notes"),
            demo_hover_edit: TextEdit::new("Design Tokens"),
            demo_solid_edit, demo_breath_edit,
            text_edit: TextEdit::new("Liquid Glass Studio"), text_invalid: false,
            secure_edit: TextEdit::new("tahoe-27.0.2"), secure_revealed: false,
            search_content_edit: TextEdit::new("Liquid Glass"),
            search_demo_edit: TextEdit::new("ControlSize"),
            search_dialog_edit: TextEdit::new("Sidebar"),
            combo_edit: TextEdit::new("MacWindowChrome"), combo_open: false,
            popup_selected: 2, popup_open: false, popup_chevron_selected: 1, popup_chevron_open: false,
            pulldown_open: false, pulldown_last: "Duplicate".to_owned(),
            stepper_no_field: 8.0, stepper_inside: 24.0, stepper_outside: 16.0,
            well_color: MacAccent::Blue.color(true, false), well_open: false,
            well_wheel_active: false, image_well_targeted: false,
            progress_value: 0.64, progress_auto: false, disclosure_open: true,
            disclosure_glass_open: false, tag_selected: 0, removable_tags: default_removable_tags(),
            container_chrome_tab: 1,
            container_sidebar_mode: SidebarPresentationMode::EdgeToEdge,
            container_sidebar_density: SidebarRowDensity::Medium,
            container_sidebar_edge: ScrollEdgeStyle::Soft,
            container_sidebar_collapsed: false, container_sidebar_folder_open: true,
            container_sidebar_selected: 0, container_util_tab: 0,
            container_form_wifi: true, container_form_notifications: true,
            container_table_sort_col: "name".to_owned(),
            container_table_sort_dir: SortDirection::Ascending,
            container_table_selected: 0, container_list_selected: 0,
            container_outline_src_open: true, container_outline_crates_open: true,
            container_outline_selected: "macos-kit".to_owned(),
            container_scroll_edge: ScrollEdgeStyle::Soft,
            container_scroll_state: MacScrollState::new(),
            container_split_state: SplitViewPreset::Window.collapse_state(),
            active_overlay: OverlayKind::None, overlay_menu_checked: true,
            overlay_menu_last_action: "None".to_owned(), overlay_menu_flash: None,
            overlay_menu_alt_override: false, popup_menu, inline_menu,
            modal_save_dialog, inline_save_dialog,
            overlay_popover_edge: PopoverEdge::Top, overlay_popover_align: PopoverArrowAlignment::Center,
            overlay_popover_true_tone: true, overlay_popover_auto_bright: true,
            overlay_alert_layout: AlertLayout::SideBySide, overlay_alert_scrim: false,
            overlay_save_size: SaveDialogSize::Small, overlay_sheet_motion: default_sheet_motion(),
            overlay_sheet_include_variants: true, tooltip_pool: TooltipWarmupPool::new(),
            tooltip_hovered: false, tooltip_demo_open: false,
            overlay_notif_stacked: false, overlay_notif_thumbnail: true,
            overlay_hud_level: 72, overlay_hud_muted: false, overlay_hud_brightness: false,
            notification_lane: NotificationLane::new(), system_hud_slot: SystemHudSlot::new(),
            motion_spring_duration: 0.24, motion_spring_zeta: 0.78, motion_bento_active: 0,
            motion_target_flipped: false, motion_spring_probe: AnalyticSpring1D::normalized(0.0),
            motion_switch_on: true, motion_switch_lens: true,
            motion_slider_val: 0.58, motion_slider_dragging: true,
            motion_popover_open: true, motion_popover_edge: PopoverEdge::Top,
            motion_menubar_height: MenuBarHeightMode::Notch45,
            motion_menubar_polarity: MenuBarPolarityState::new(MenuBarPolarity::OverDark),
            motion_dock: DockPreviewState::default(),
            optical_bank, lab_specs_by_kind, lab_specimen: LabSpecimenKind::Switch,
            lab_backdrop: LabBackdropKind::DiagonalStripesRuler, lab_backdrop_menu_open: false,
            lab_debug_view: ShaderDebugView::FinalComposite, lab_spec,
            lab_osc: DualSpringOscilloscope::new(1.0, 0.0), lab_jelly: FreeLensJelly2D::new(),
            lab_popover_side: PopoverArrowSide::Top, lab_popover_align: PopoverArrowAlign::Start,
            lab_free_lens_offset: [0.0, 0.0], lab_loupe_focus: None, lab_dragging: false,
            lab_drag_start_pos: 1.0, lab_drag_start_offset: [0.0, 0.0],
            lab_rack_scroll: MacScrollState::new(), lab_drawer_open: [true, true, true],
            lab_last_param_click: None, lab_toast: None,
            lab_switch_on: true, lab_slider_val: 0.68, lab_slider_dragging: false,
            lab_center_slider_val: 0.36, lab_center_slider_dragging: false,
            lab_segmented_idx: 1, lab_search_edit: TextEdit::new(""), lab_search_submitted: None,
            lab_input_edit: TextEdit::new("Liquid Glass 27"), lab_input_submitted: None,
            lab_button_clicks: 0, lab_popover_true_tone: true, lab_popover_exposure: 0.65,
            lab_player_playing: false, lab_player_track_idx: 0, lab_player_progress: 0.34,
            lab_click_pulse_rem_s: 0.0, lab_free_lens_last_drag: None,
            lab_free_lens_drag_vel: [0.0, 0.0],
            last_poll_secs: None, scaled_clock_secs: 0.0, wall_clock_secs: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use rune::Spring;

    use super::*;

    #[test]
    fn page_registry_and_search_filter_cover_all_10_pages() {
        assert_eq!(StudioPageId::ALL.len(), 10);
        for page in StudioPageId::ALL {
            assert_eq!(StudioPageId::from_slug(page.slug()), Some(page));
        }
        assert_eq!(StudioPageId::from_slug("motion_lab"), Some(StudioPageId::MotionLab));
        assert_eq!(StudioPageId::filter_pages("").len(), 10);

        let lens_hits = StudioPageId::filter_pages("MagnifyLens");
        assert!(lens_hits.contains(&StudioPageId::Toggles));
        assert!(lens_hits.contains(&StudioPageId::Sliders));
        assert!(lens_hits.contains(&StudioPageId::MotionLab));

        let zh_hits = StudioPageId::filter_pages("鱼眼");
        assert_eq!(zh_hits, vec![StudioPageId::MotionLab]);
    }

    #[test]
    fn backdrop_time_scale_and_spring_parameters_resolve_cleanly() {
        for bd in StudioBackdrop::ALL {
            assert_eq!(StudioBackdrop::from_slug(bd.slug()), Some(bd));
        }
        assert_eq!(StudioBackdrop::from_slug("pure-white"), Some(StudioBackdrop::PureWhite));

        let mut st = StudioState::new();
        assert_eq!(st.time_scale_preset_index(), Some(2));
        st.select_time_scale_preset(0);
        assert_eq!(st.time_scale, 0.25);
        assert_eq!(st.effective_time_scale(), 0.25);

        st.theme.reduce_motion = true;
        assert_eq!(st.effective_time_scale(), 1.0);
        assert_eq!(st.custom_spring(), Spring::NONE);

        st.theme.reduce_motion = false;
        st.motion_spring_duration = 0.25;
        st.motion_spring_zeta = 0.80;
        let sp = st.custom_spring();
        assert!((sp.duration - 0.25).abs() < 1e-6);
        assert!((sp.zeta() - 0.80).abs() < 1e-5);
    }
}
