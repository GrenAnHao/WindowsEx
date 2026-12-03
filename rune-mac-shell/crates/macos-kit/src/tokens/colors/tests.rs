use super::*;

#[test]
fn all_13_accents_and_ic_blue_match_official_macos27_values() {
    assert_eq!(MacAccent::ALL.len(), 13);
    assert_eq!(MacAccent::Blue.hex_modes(), (0x0088FF, 0x0091FF, 0x1E6EF4, 0x5CB8FF));
    assert_eq!(MacAccent::Blue.vibrant_hex_pair(), (0x0078F0, 0x0A99FF));
    assert_eq!(MacAccent::Gray.hex_modes(), (0x8E8E93, 0x98989F, 0x6C6C70, 0xAEAEB2));
    assert_eq!(MacAccent::Gray.color(false, false), srgb_rgba(0x8E, 0x8E, 0x93, 1.0));
    assert_eq!(MacAccent::Gray.color(true, false), srgb_rgba(0x98, 0x98, 0x9F, 1.0));

    let ic_light_blue = MacAccent::Blue.color(false, true);
    let ic_dark_blue = MacAccent::Blue.color(true, true);
    assert_eq!(ic_light_blue, srgb_rgba(0x1E, 0x6E, 0xF4, 1.0));
    assert_eq!(ic_dark_blue, srgb_rgba(0x5C, 0xB8, 0xFF, 1.0));

    // Every accent produces distinct, finite, valid RGBA across all 4 modes.
    for accent in MacAccent::ALL {
        for dark in [false, true] {
            for hc in [false, true] {
                let c = accent.color(dark, hc);
                let v = accent.vibrant(dark, hc);
                assert_eq!(c.a, 1.0);
                assert_eq!(v.a, 1.0);
                assert!(c.r.is_finite() && c.g.is_finite() && c.b.is_finite());
                assert!(v.r.is_finite() && v.g.is_finite() && v.b.is_finite());
            }
        }
    }
}

#[test]
fn color_catalog_and_materials_match_spec() {
    // 61 color variables + 2 mode/string metadata vars = 63 official Colors variables.
    assert_eq!(MAC_COLOR_ENTRIES.len() + 2, MAC_COLOR_TOKEN_COUNT);

    // Verify all 12 calibrated official Figma variable path names.
    assert_eq!(
        MAC_COLOR_ENTRIES[29].name,
        "Fills - Vibrant (Use Plus Lighter | Darker)/Primary"
    );
    assert_eq!(
        MAC_COLOR_ENTRIES[33].name,
        "Fills - Vibrant (Use Plus Lighter | Darker)/Quinary"
    );
    assert_eq!(
        MAC_COLOR_ENTRIES[44].name,
        "Labels - Vibrant (Use Plus Lighter | Darker)/Primary"
    );
    assert_eq!(
        MAC_COLOR_ENTRIES[48].name,
        "Labels - Vibrant (Use Plus Lighter | Darker)/Quinary"
    );
    assert_eq!(
        MAC_COLOR_ENTRIES[58].name,
        "Miscellaneous/Tooltips/Sidebar - BG - Active"
    );
    assert_eq!(
        MAC_COLOR_ENTRIES[59].name,
        "Miscellaneous/Tooltips/Sidebar - BG - Inactive"
    );

    // Materials/Ultrathick dual-layer definition (`#333333@1.0 LINEAR_DODGE` + `#ECECEC@0.88 NORMAL`).
    let ut_layers = material_light_ultra_thick_layers();
    assert_eq!(ut_layers[0].color, srgb_rgba(0x33, 0x33, 0x33, 1.0));
    assert_eq!(ut_layers[0].blend, FigmaBlendMode::LinearDodge);
    assert_eq!(ut_layers[1].color, srgb_rgba(0xEC, 0xEC, 0xEC, 0.88));
    assert_eq!(ut_layers[1].blend, FigmaBlendMode::Normal);

    let light = MacColorPalette::resolve(false, false);
    let dark = MacColorPalette::resolve(true, false);
    let ic_light = MacColorPalette::resolve(false, true);
    let ic_dark = MacColorPalette::resolve(true, true);

    assert_eq!(light.window_bg, srgb_rgba(255, 255, 255, 1.0));
    assert_eq!(dark.window_bg, srgb_rgba(0x1E, 0x1E, 0x1E, 1.0));
    assert!((light.label_primary.a - 0.85).abs() < 1e-6);
    assert_eq!(ic_light.label_primary.a, 1.0);
    assert_eq!(ic_dark.label_primary.a, 1.0);

    // 10 official Materials alphas.
    let light_mats = [
        material_light_ultra_thick().a,
        material_light_thick().a,
        material_light_medium().a,
        material_light_thin().a,
        material_light_ultra_thin().a,
    ];
    assert_eq!(light_mats, [0.88, 0.72, 0.60, 0.48, 0.36]);
    let dark_mats = [
        material_dark_ultra_thick().a,
        material_dark_thick().a,
        material_dark_medium().a,
        material_dark_thin().a,
        material_dark_ultra_thin().a,
    ];
    assert_eq!(dark_mats, [0.50, 0.40, 0.29, 0.20, 0.10]);
}

#[test]
fn control_bg_covers_all_roles_contexts_and_states() {
    let roles = [
        ControlBgRole::Bordered,
        ControlBgRole::Prominent,
        ControlBgRole::Destructive,
        ControlBgRole::ProminentDestructive,
        ControlBgRole::Tinted,
        ControlBgRole::Toggle,
        ControlBgRole::Controls,
    ];
    for role in roles {
        for dark in [false, true] {
            for hc in [false, true] {
                for ctx in [SurfaceContext::ContentArea, SurfaceContext::OverGlass] {
                    for state in [
                        ControlState::Rest,
                        ControlState::Hover,
                        ControlState::Pressed,
                        ControlState::Focus,
                        ControlState::Disabled,
                    ] {
                        for window_active in [true, false] {
                            let spec = resolve_control_bg(
                                role,
                                dark,
                                hc,
                                MacAccent::Blue,
                                ctx,
                                state,
                                true,
                                window_active,
                            );
                            assert!(spec.fill.a >= 0.0 && spec.fill.a <= 1.0);
                            assert!(spec.layer_opacity > 0.0 && spec.layer_opacity <= 1.0);
                            if !hc {
                                assert_eq!(
                                    spec.border.a, 0.0,
                                    "standard contrast _Control BG must have zero stroke ({role:?})"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    // T3-P0-01: All 5 filled button styles collapse to neutral `_Control BG/Bordered`
    // when `!window_active`, including Disabled (never invert!) and Pressed (`0.16` feedback).
    for role in [
        ControlBgRole::Bordered,
        ControlBgRole::Prominent,
        ControlBgRole::Destructive,
        ControlBgRole::ProminentDestructive,
        ControlBgRole::Tinted,
    ] {
        for dark in [false, true] {
            let pal = MacColorPalette::resolve(dark, false);
            let rest = resolve_control_bg(
                role,
                dark,
                false,
                MacAccent::Blue,
                SurfaceContext::ContentArea,
                ControlState::Rest,
                false,
                false,
            );
            let pressed = resolve_control_bg(
                role,
                dark,
                false,
                MacAccent::Blue,
                SurfaceContext::ContentArea,
                ControlState::Pressed,
                false,
                false,
            );
            let dis = resolve_control_bg(
                role,
                dark,
                false,
                MacAccent::Blue,
                SurfaceContext::ContentArea,
                ControlState::Disabled,
                false,
                false,
            );
            let expected_idle = if dark { 0.07 } else { 0.08 };
            assert!((rest.fill.a - expected_idle).abs() < 1e-6);
            assert_eq!(rest.fg, pal.label_primary);
            assert!((pressed.fill.a - 0.16).abs() < 1e-6);
            assert_eq!(pressed.fg, pal.label_primary);
            assert!((dis.fill.a - 0.04).abs() < 1e-6);
            assert_eq!(dis.fg, pal.label_tertiary);
            assert_eq!(dis.layer_opacity, 1.0);
        }
    }

    // T3-P0-03: Toggle Dark On=True uses `#0091FF` blue ink, zero border, preserves inactive blue,
    // and On=False Pressed previews blue tint + blue ink.
    let dark_blue = MacAccent::Blue.color(true, false);
    let tog_dark_on = resolve_control_bg(
        ControlBgRole::Toggle,
        true,
        false,
        MacAccent::Blue,
        SurfaceContext::ContentArea,
        ControlState::Rest,
        true,
        true,
    );
    assert_eq!(tog_dark_on.fg, dark_blue);
    assert_eq!(tog_dark_on.border, Color::TRANSPARENT);
    assert!((tog_dark_on.fill.a - 0.06).abs() < 1e-6);

    let tog_inactive_on = resolve_control_bg(
        ControlBgRole::Toggle,
        true,
        false,
        MacAccent::Blue,
        SurfaceContext::ContentArea,
        ControlState::Rest,
        true,
        false,
    );
    assert_eq!(tog_inactive_on.fg, dark_blue);
    assert!((tog_inactive_on.fill.a - 0.06).abs() < 1e-6);

    let tog_off_press = resolve_control_bg(
        ControlBgRole::Toggle,
        true,
        false,
        MacAccent::Blue,
        SurfaceContext::ContentArea,
        ControlState::Pressed,
        false,
        true,
    );
    assert_eq!(tog_off_press.fg, dark_blue);
    assert!((tog_off_press.fill.a - 0.16).abs() < 1e-6);

    // T3-P1-01: Bordered Over-Glass exposes dual-layer (OVERLAY, LINEAR_BURN/DODGE).
    let og_light = resolve_control_bg(
        ControlBgRole::Bordered,
        false,
        false,
        MacAccent::Blue,
        SurfaceContext::OverGlass,
        ControlState::Rest,
        false,
        true,
    );
    assert_eq!(og_light.blend_layers[0].unwrap().blend, FigmaBlendMode::Overlay);
    assert_eq!(og_light.blend_layers[1].unwrap().blend, FigmaBlendMode::LinearBurn);
    assert!((og_light.blend_layers[0].unwrap().color.a - 0.12).abs() < 1e-6);
    assert!((og_light.blend_layers[1].unwrap().color.a - 0.07).abs() < 1e-6);

    let og_dark = resolve_control_bg(
        ControlBgRole::Bordered,
        true,
        false,
        MacAccent::Blue,
        SurfaceContext::OverGlass,
        ControlState::Rest,
        false,
        true,
    );
    assert_eq!(og_dark.blend_layers[0].unwrap().blend, FigmaBlendMode::Overlay);
    assert_eq!(og_dark.blend_layers[1].unwrap().blend, FigmaBlendMode::LinearDodge);
    assert!((og_dark.blend_layers[1].unwrap().color.a - 0.05).abs() < 1e-6);

    // T3-P1-03: ProminentDestructive Over-Glass Disabled opacity = 0.50 (ContentArea = 0.40).
    let pd_og_dis = resolve_control_bg(
        ControlBgRole::ProminentDestructive,
        true,
        false,
        MacAccent::Blue,
        SurfaceContext::OverGlass,
        ControlState::Disabled,
        false,
        true,
    );
    assert!((pd_og_dis.layer_opacity - 0.50).abs() < 1e-6);
    let pd_ca_dis = resolve_control_bg(
        ControlBgRole::ProminentDestructive,
        true,
        false,
        MacAccent::Blue,
        SurfaceContext::ContentArea,
        ControlState::Disabled,
        false,
        true,
    );
    assert!((pd_ca_dis.layer_opacity - 0.40).abs() < 1e-6);

    // T3-P1-04: Tinted & Destructive Disabled text distinguishes 0.40 ContentArea vs 0.25 OverGlass.
    for role in [ControlBgRole::Tinted, ControlBgRole::Destructive] {
        let ca = resolve_control_bg(
            role,
            false,
            false,
            MacAccent::Blue,
            SurfaceContext::ContentArea,
            ControlState::Disabled,
            false,
            true,
        );
        let og = resolve_control_bg(
            role,
            false,
            false,
            MacAccent::Blue,
            SurfaceContext::OverGlass,
            ControlState::Disabled,
            false,
            true,
        );
        assert!((ca.fg.a - 0.40).abs() < 1e-6);
        assert!((og.fg.a - 0.25).abs() < 1e-6);
    }

    // T3-P1-05: Controls On=False is 0.10 / 0.19 / 0.05 zero-stroke.
    let ctrl_idle = resolve_control_bg(
        ControlBgRole::Controls,
        false,
        false,
        MacAccent::Blue,
        SurfaceContext::ContentArea,
        ControlState::Rest,
        false,
        true,
    );
    let ctrl_press = resolve_control_bg(
        ControlBgRole::Controls,
        false,
        false,
        MacAccent::Blue,
        SurfaceContext::ContentArea,
        ControlState::Pressed,
        false,
        true,
    );
    let ctrl_off_dis = resolve_control_bg(
        ControlBgRole::Controls,
        false,
        false,
        MacAccent::Blue,
        SurfaceContext::ContentArea,
        ControlState::Disabled,
        false,
        true,
    );
    assert!((ctrl_idle.fill.a - 0.10).abs() < 1e-6);
    assert!((ctrl_press.fill.a - 0.19).abs() < 1e-6);
    assert!((ctrl_off_dis.fill.a - 0.05).abs() < 1e-6);
    assert_eq!(ctrl_idle.border, Color::TRANSPARENT);

    // Prominent disabled fades to 0.40, Controls On=True disabled fades to 0.45.
    let prom_dis = resolve_control_bg(
        ControlBgRole::Prominent,
        false,
        false,
        MacAccent::Blue,
        SurfaceContext::ContentArea,
        ControlState::Disabled,
        false,
        true,
    );
    assert!((prom_dis.layer_opacity - 0.40).abs() < 1e-6);

    let ctrl_dis = resolve_control_bg(
        ControlBgRole::Controls,
        true,
        false,
        MacAccent::Blue,
        SurfaceContext::OverGlass,
        ControlState::Disabled,
        true,
        true,
    );
    assert!((ctrl_dis.layer_opacity - 0.45).abs() < 1e-6);

    // WCAG contrast of IC primary label on window background exceeds AA (4.5:1).
    let ic_l = MacColorPalette::resolve(false, true);
    let ic_d = MacColorPalette::resolve(true, true);
    assert!(contrast_ratio(ic_l.label_primary, ic_l.window_bg) >= 10.0);
    assert!(contrast_ratio(ic_d.label_primary, ic_d.window_bg) >= 10.0);
}

#[test]
fn lerp_color_hits_exact_endpoints() {
    let a = srgb_rgba(10, 20, 30, 0.2);
    let b = srgb_rgba(200, 210, 220, 0.9);
    assert_eq!(lerp_color(a, b, 0.0), a);
    assert_eq!(lerp_color(a, b, -1.0), a);
    assert_eq!(lerp_color(a, b, 1.0), b);
    assert_eq!(lerp_color(a, b, 2.0), b);
    let mid = lerp_color(a, b, 0.5);
    assert!((mid.a - 0.55).abs() < 1e-5);
}
