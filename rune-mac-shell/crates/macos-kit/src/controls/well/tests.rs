use super::*;
use rune::{Cx, Env, Runtime};

#[derive(Default)]
struct App {
    picked: Option<Color>,
    well_clicks: u32,
    wheel_clicks: u32,
    open: bool,
    wheel_active: bool,
}

fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .expect("keyed element")
        .rect
}

#[test]
fn color_well_sizes_and_image_well_30x30_render_accurately() {
    let red = MacAccent::Red.color(false, false);
    let green = MacAccent::Green.color(false, false);
    let blue = MacAccent::Blue.color(false, false);

    fn view(s: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::light();
        let red = MacAccent::Red.color(false, false);
        let green = MacAccent::Green.color(false, false);
        let blue = MacAccent::Blue.color(false, false);
        let mut layer = Vec::new();
        let cw = MacColorWell::new("cw", blue)
            .well_style(ColorWellStyle::Expanded)
            .swatches([red, green, blue])
            .open(s.open)
            .on_press(|s: &mut App| s.open = !s.open)
            .on_pick_color(|s: &mut App, c| {
                s.picked = Some(c);
                s.open = false;
            })
            .build_with_layer(&th, &mut layer);
        col()
            .padding(12.0)
            .gap(8.0)
            .child(cw)
            .child(
                MacColorWell::new("cw-min", green)
                    .well_style(ColorWellStyle::Minimal)
                    .selected(true)
                    .build(&th),
            )
            .child(
                MacColorWheel::new("wheel")
                    .active(s.wheel_active)
                    .on_press(|s: &mut App| {
                        s.wheel_clicks += 1;
                        s.wheel_active = !s.wheel_active;
                    })
                    .build(&th),
            )
            .child(
                MacColorWheel::new("wheel-ring")
                    .color(Some(red))
                    .build(&th),
            )
            .child(
                MacImageWell::new()
                    .key("iw")
                    .on_press(|s: &mut App| s.well_clicks += 1)
                    .build(&th),
            )
            .children(layer)
    }

    let mut rt = Runtime::new(App::default(), view, (320.0, 320.0), Env::new(false, 1.0));
    rt.frame(0.0);

    // Image Well: 30×30 outer, 24×24 inner image frame (`3.0 pt` uniform inset).
    let iwr = rect_of(&rt, "iw");
    assert_eq!((iwr[2], iwr[3]), (30.0, 30.0));
    let img_r = rect_of(&rt, "image");
    assert_eq!((img_r[2], img_r[3]), (24.0, 24.0));
    assert_eq!((img_r[0] - iwr[0], img_r[1] - iwr[1]), (3.0, 3.0));

    // Color Picker Wheel: exact 28×28 diameter, clickable active state.
    let wr = rect_of(&rt, "wheel");
    assert_eq!((wr[2], wr[3]), (28.0, 28.0));
    rt.pointer_down(wr[0] + wr[2] * 0.5, wr[1] + wr[3] * 0.5);
    rt.pointer_up(wr[0] + wr[2] * 0.5, wr[1] + wr[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.wheel_clicks, 1);
    assert!(rt.state.wheel_active);

    // Ring variant (`121:12521`): 28×28 outer, 18×18 centered inner swatch.
    let wsr = rect_of(&rt, "wheel-swatch");
    assert_eq!((wsr[2], wsr[3]), (18.0, 18.0));

    // Minimal ColorWell at Medium: 48×24 outer with fixed 3pt inset -> 42×18 swatch.
    let cwm = rect_of(&rt, "cw-min");
    assert_eq!((cwm[2], cwm[3]), (48.0, 24.0));

    // Expanded ColorWell opens popover & picks swatch.
    let cwr = rect_of(&rt, "cw");
    assert_eq!(cwr[3], 24.0);
    rt.pointer_down(cwr[0] + cwr[2] * 0.5, cwr[1] + cwr[3] * 0.5);
    rt.pointer_up(cwr[0] + cwr[2] * 0.5, cwr[1] + cwr[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.open);

    let sw0 = rect_of(&rt, "well-sw-0");
    rt.pointer_down(sw0[0] + sw0[2] * 0.5, sw0[1] + sw0[3] * 0.5);
    rt.pointer_up(sw0[0] + sw0[2] * 0.5, sw0[1] + sw0[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.picked, Some(red));
    let _ = (green, blue);
}

fn maybe_save_qa_png(name: &str, w: u32, h: u32, rgba: &[u8]) {
    if let Ok(dir) = std::env::var("MACOS_KIT_B3B_QA_DIR") {
        let path = std::path::PathBuf::from(dir).join(name);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(file) = std::fs::File::create(&path) {
            let writer = std::io::BufWriter::new(file);
            let mut enc = png::Encoder::new(writer, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            if let Ok(mut pw) = enc.write_header() {
                let _ = pw.write_image_data(rgba);
            }
        }
    }
}

#[test]
fn offscreen_gpu_wells_disclosure_and_badges_visual_qa() {
    use crate::controls::badge::{
        BadgeStyle, DividerStyle, KeycapStyle, MacBadge, MacDivider, MacKeycap, MacTag, TagStyle,
    };
    use crate::controls::disclosure::MacDisclosureButton;
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, precompiled_misses};

    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    fn build_sheet(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        let green = MacAccent::Green.color(theme.dark, theme.high_contrast);
        let red = MacAccent::Red.color(theme.dark, theme.high_contrast);
        let bg = if theme.dark {
            srgb_rgba(30, 30, 30, 1.0)
        } else {
            srgb_rgba(248, 247, 244, 1.0)
        };

        // Row 1: ColorWell 5 sizes (Idle) + Selected + Disabled + Expanded
        let mut cw_row = row().gap(10.0).center_y();
        for sz in ControlSize::ALL {
            cw_row = cw_row.child(
                MacColorWell::new(format!("cw-{}", sz.mode_name()), green)
                    .size(sz)
                    .build(theme),
            );
        }
        cw_row = cw_row
            .child(MacColorWell::new("cw-sel", green).selected(true).build(theme))
            .child(MacColorWell::new("cw-dis", green).disabled(true).build(theme))
            .child(
                MacColorWell::new("cw-exp", green)
                    .well_style(ColorWellStyle::Expanded)
                    .open(true)
                    .build(theme),
            );

        // Row 2: MacColorWheel (Full, Ring, Active, Disabled) + MacImageWell (Enabled, Disabled, Drop)
        let wheel_img_row = row()
            .gap(14.0)
            .center_y()
            .child(MacColorWheel::new("w-full").build(theme))
            .child(MacColorWheel::new("w-ring").color(Some(red)).build(theme))
            .child(MacColorWheel::new("w-act").active(true).build(theme))
            .child(MacColorWheel::new("w-dis").disabled(true).build(theme))
            .child(MacImageWell::new().key("iw-en").icon(&MacIcon::SPARKLES).build(theme))
            .child(MacImageWell::new().key("iw-dis").icon(&MacIcon::SPARKLES).disabled(true).build(theme))
            .child(MacImageWell::new().key("iw-drop").icon(&MacIcon::FOLDER).drop_targeted(true).build(theme));

        // Row 3: DisclosureButton 5 sizes (Closed / Expanded / Disabled) in ContentArea
        let mut disc_row = row().gap(10.0).center_y();
        for sz in ControlSize::ALL {
            disc_row = disc_row.child(MacDisclosureButton::new(false).size(sz).build(theme));
        }
        disc_row = disc_row
            .child(MacDisclosureButton::new(true).build(theme))
            .child(MacDisclosureButton::new(false).state(ControlState::Pressed).build(theme))
            .child(MacDisclosureButton::new(false).disabled(true).build(theme));

        // Row 4: OverGlass strip with DisclosureButton + Badge + Tag + Keycap + Divider
        let over = theme.over_glass();
        let over_strip = row()
            .w_full()
            .h(52.0)
            .radius(12.0)
            .px(12.0)
            .gap(10.0)
            .center_y()
            .child(
                row()
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .clip_rounded(12.0)
                    .child(el().w(140.0).h_full().fill(srgb_rgba(248, 247, 244, 1.0)))
                    .child(el().w(140.0).h_full().fill(srgb_rgba(0, 136, 255, 1.0)))
                    .child(el().w(140.0).h_full().fill(srgb_rgba(52, 199, 89, 1.0)))
                    .child(el().grow(1.0).h_full().fill(srgb_rgba(24, 26, 32, 1.0))),
            )
            .child(MacDisclosureButton::new(false).build(&over))
            .child(MacDisclosureButton::new(true).state(ControlState::Pressed).build(&over))
            .child(MacDisclosureButton::new(false).disabled(true).build(&over))
            .child(MacBadge::new("OverGlass").badge_style(BadgeStyle::OverGlass).build(&over))
            .child(MacBadge::new("10pt").size(ControlSize::Mini).badge_style(BadgeStyle::Accent).build(&over))
            .child(MacTag::new("Glass Tag").removable(true).build(&over))
            .child(MacKeycap::new(&["⌘", "⇧", "K"]).keycap_style(KeycapStyle::Translucent).build(&over))
            .child(el().w(1.0).h(24.0).child(MacDivider::vertical().divider_style(DividerStyle::Hairline).build(&over)));

        // Row 5: ContentArea Badges, Tags, Keycaps, Divider
        let misc_row = row()
            .gap(8.0)
            .center_y()
            .child(MacBadge::new("Neutral").build(theme))
            .child(MacBadge::new("Mini").size(ControlSize::Mini).badge_style(BadgeStyle::Success).build(theme))
            .child(MacTag::new("SwiftUI").tag_style(TagStyle::Tinted(MacAccent::Blue)).removable(true).build(theme))
            .child(MacKeycap::new(&["⌘", "K"]).build(theme))
            .child(MacKeycap::new(&["Esc"]).size(ControlSize::Mini).build(theme));

        col()
            .w_full()
            .h_full()
            .fill(bg)
            .padding(16.0)
            .gap(14.0)
            .child(cw_row)
            .child(wheel_img_row)
            .child(disc_row)
            .child(over_strip)
            .child(misc_row)
    }

    let (w_pt, h_pt, scale) = (640.0, 290.0, 2.0_f32);
    let (pw, ph) = ((w_pt * scale) as u32, (h_pt * scale) as u32);
    let off = Offscreen::new(&gpu.device, pw, ph);

    for (name, theme) in [
        ("b3b_wells_disc_light.png", MacTheme::light()),
        ("b3b_wells_disc_dark.png", MacTheme::dark()),
        (
            "b3b_wells_disc_dark_rt.png",
            MacTheme::dark().with_reduce_transparency(true),
        ),
    ] {
        let mut rt = Runtime::new(theme, build_sheet, (w_pt, h_pt), Env::new(theme.dark, scale));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &off,
            &mut rt,
        );
        let rgba = off.read(&gpu.device);
        assert_eq!(rgba.len(), (pw * ph * 4) as usize);
        maybe_save_qa_png(name, pw, ph, &rgba);
    }
    if let Some(misses) = precompiled_misses(&gpu.device) {
        assert_eq!(misses, 0);
    }
    if let Some(misses) = macos_optical::precompiled_misses(&gpu.device) {
        assert_eq!(misses, 0);
    }
}
