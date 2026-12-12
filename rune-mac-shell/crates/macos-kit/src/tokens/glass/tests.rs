use super::*;

#[test]
fn all_concentric_specs_obey_concentricity_law_and_shadow_headroom() {
    assert!(!CONCENTRIC_CORNER_SPECS.is_empty());
    for spec in CONCENTRIC_CORNER_SPECS {
        let err = spec.error_dip();
        assert!(
            err <= CONCENTRICITY_MAX_ERROR_DIP,
            "concentricity violated for {}: |{} - ({} + {})| = {} > {}",
            spec.name,
            spec.r_outer,
            spec.r_inner,
            spec.padding,
            err,
            CONCENTRICITY_MAX_ERROR_DIP
        );
    }

    // Shadow margin must satisfy >= 2.5 * max_shadow_sigma for both compact & window elevations.
    const {
        assert!(POPOVER_SHADOW_MARGIN_DIP >= 2.5 * MAX_FLOATING_SHADOW_RADIUS_DIP);
        assert!(WINDOW_SHADOW_MARGIN_DIP >= 2.5 * WINDOW_ACTIVE_SHADOW_SIGMA_DIP);
        assert!(WINDOW_SHADOW_MARGIN_DIP >= 2.5 * MENU_POPOVER_SHADOW_SIGMA_DIP);
    }

    assert_eq!(MATERIAL_BLUR_SIGMA_DIP, 30.0);
    assert_eq!(WINDOW_SHADOW_MARGIN_DIP, 72.0);
}

#[test]
fn all_8_glass_tiers_and_9_official_presets_and_elevations_match_spec() {
    assert_eq!(GlassTier::ALL.len(), 8);
    assert_eq!(LIQUID_GLASS_PRESETS.len(), 9);
    assert_eq!(MaterialThickness::ALL.len(), 5);

    assert_eq!(GlassTier::Small.spec().frost_sigma, 6.0);
    assert_eq!(GlassTier::SmallTinted.spec().frost_sigma, 6.0);
    assert_eq!(GlassTier::SmallTinted.preset().tint_backing, Some((0xFFFFFF, 0.94)));
    assert!(!GlassTier::SmallInactive.spec().has_glass_effect);
    assert_eq!(GlassTier::SmallInactive.spec().frost_sigma, 0.0);
    assert_eq!(GlassTier::SmallInactive.spec().corner_smoothing, 1.0);
    assert_eq!(GlassTier::MediumLarge.spec().frost_sigma, 16.0);
    assert_eq!(GlassTier::MediumLarge.spec().default_radius, 34.0);
    assert_eq!(DOCK_GLASS_PRESET.frost_radius, 16.0);
    assert_eq!(DOCK_GLASS_PRESET.light_intensity, 0.10);
    assert_eq!(DOCK_GLASS_PRESET.default_radius, 15.0);
    assert_eq!(DOCK_GLASS_PRESET.dark_inner_shadows.len(), 4);
    assert_eq!(GlassTier::Menu.spec().frost_sigma, 25.0);
    assert_eq!(GlassTier::Menu.spec().dispersion, 0.40);
    assert_eq!(GlassTier::Menu.preset().shell_corner_smoothing, 1.0);
    assert_eq!(GlassTier::Popover.spec().frost_sigma, 26.0);
    assert_eq!(GlassTier::Popover.spec().splay, 0.40);
    assert_eq!(GlassTier::Notification.spec().frost_sigma, 25.0);
    assert_eq!(GlassTier::MagnifyLens.spec().frost_sigma, 0.0);
    assert_eq!(GlassTier::MagnifyLens.spec().refraction_intensity, 0.90);
    assert_eq!(GlassTier::MagnifyLens.preset().hollow_shadow, Some((7.0, 6.0, 0.50)));

    // Elevation shadow specs.
    let win_act_d = FloatingElevation::WindowActive.shadow_spec(true);
    let win_act_l = FloatingElevation::WindowActive.shadow_spec(false);
    assert_eq!(win_act_d.primary.offset_y_dip, 18.0);
    assert_eq!(win_act_d.primary.figma_radius_dip, 54.0);
    assert_eq!(win_act_d.primary.alpha, 0.57);
    assert_eq!(win_act_l.primary.alpha, 0.30);
    assert_eq!(win_act_d.secondary.unwrap().alpha, 0.80);

    let win_inact = FloatingElevation::WindowInactive.shadow_spec(true);
    assert_eq!((win_inact.primary.offset_y_dip, win_inact.primary.figma_radius_dip, win_inact.primary.alpha), (7.0, 21.0, 0.35));
    assert_eq!(win_inact.secondary.unwrap().alpha, 0.80);

    let util = FloatingElevation::UtilityPanel.shadow_spec(false);
    assert_eq!((util.primary.offset_y_dip, util.primary.figma_radius_dip, util.primary.alpha), (5.0, 20.0, 0.30));
    assert!(util.secondary.is_none());

    let menu = FloatingElevation::MenuPopover.shadow_spec(true);
    assert_eq!((menu.primary.offset_y_dip, menu.primary.figma_radius_dip, menu.primary.alpha), (8.0, 48.0, 0.45));
}

#[test]
fn four_tier_optical_density_ladder_and_input_three_state_specs_match_contract() {
    // Tier 1: TransientLens
    let t1_d = OpticalDensityTier::TransientLens.spec(true);
    let t1_l = OpticalDensityTier::TransientLens.spec(false);
    assert!(t1_d.blur_sigma_px <= OPTICAL_TIER1_BLUR_SIGMA_MAX_PX);
    assert!((t1_d.base_tint_srgb[3] - 0.03).abs() < 1e-6);
    assert!((t1_l.base_tint_srgb[3] - 0.05).abs() < 1e-6);

    // Tier 2: FloatingMenuAndPopover
    let t2_d = OpticalDensityTier::FloatingMenuAndPopover.spec(true);
    let t2_l = OpticalDensityTier::FloatingMenuAndPopover.spec(false);
    assert_eq!(t2_d.blur_sigma_px, 28.0);
    assert_eq!(t2_d.frost_radius_pt, 56.0);
    assert_eq!(t2_d.frost_mix, 1.0);
    assert!((t2_d.base_tint_srgb[3] - 0.72).abs() < 1e-6);
    assert!((t2_d.vibrancy_saturation - 1.45).abs() < 1e-6);
    assert!((t2_l.base_tint_srgb[3] - 0.74).abs() < 1e-6);
    assert!((t2_l.vibrancy_saturation - 1.18).abs() < 1e-6);
    assert_eq!(t2_d.micro_bevel_dip, 6.0);
    assert_eq!(t2_d.outer_dark_ring_dip, 0.5);
    assert!((t2_d.outer_dark_ring_alpha - 0.32).abs() < 1e-6);
    assert!((t2_l.outer_dark_ring_alpha - 0.12).abs() < 1e-6);
    assert_eq!(t2_d.top_inner_highlight_dip, 0.5);

    // Tier 3: ModalPanelAndSheet
    let t3_d = OpticalDensityTier::ModalPanelAndSheet.spec(true);
    let t3_l = OpticalDensityTier::ModalPanelAndSheet.spec(false);
    assert_eq!(t3_d.blur_sigma_px, 36.0);
    assert_eq!(t3_d.frost_radius_pt, 72.0);
    assert!((t3_d.base_tint_srgb[3] - 0.82).abs() < 1e-6);
    assert!((t3_l.base_tint_srgb[3] - 0.80).abs() < 1e-6);

    // Tier 4: SystemAlert
    let t4_d = OpticalDensityTier::SystemAlert.spec(true);
    let t4_l = OpticalDensityTier::SystemAlert.spec(false);
    assert_eq!(t4_d.blur_sigma_px, 42.0);
    assert_eq!(t4_d.frost_radius_pt, 84.0);
    assert!((t4_d.base_tint_srgb[3] - 0.88).abs() < 1e-6);
    assert!((t4_l.base_tint_srgb[3] - 0.86).abs() < 1e-6);

    // Module 6 Input 3-state smoked frosted surfaces
    let in_rest_d = input_surface_spec(InputSurfaceState::Rest, true, false, false);
    let in_rest_l = input_surface_spec(InputSurfaceState::Rest, false, false, false);
    let in_hov_d = input_surface_spec(InputSurfaceState::Hovered, true, false, false);
    let in_foc_d = input_surface_spec(InputSurfaceState::Focused, true, false, false);
    let in_foc_l = input_surface_spec(InputSurfaceState::Focused, false, false, false);
    assert_eq!(in_rest_d.blur_sigma_px, 12.0);
    assert_eq!(in_rest_d.frost_radius_pt, 24.0);
    assert!((in_rest_d.fill_srgb[3] - 0.58).abs() < 1e-6);
    assert!((in_rest_d.sheen_srgb[3] - 0.07).abs() < 1e-6);
    assert!((in_rest_l.fill_srgb[3] - 0.74).abs() < 1e-6);
    assert!((in_rest_l.sheen_srgb[3] - 0.04).abs() < 1e-6);
    assert!((in_hov_d.fill_srgb[3] - 0.66).abs() < 1e-6);
    assert!((in_hov_d.sheen_srgb[3] - 0.10).abs() < 1e-6);
    assert!((in_hov_d.border_color.a - 0.24).abs() < 1e-6);
    assert!((in_foc_d.fill_srgb[3] - 0.88).abs() < 1e-6);
    assert!((in_foc_l.fill_srgb[3] - 0.96).abs() < 1e-6);

    // Reduce Transparency collapses blur to 0 and matte opacity >= 0.96
    let in_rt = input_surface_spec(InputSurfaceState::Rest, true, true, false);
    assert_eq!(in_rt.blur_sigma_px, 0.0);
    assert!(in_rt.fill_srgb[3] >= 0.96);
}
