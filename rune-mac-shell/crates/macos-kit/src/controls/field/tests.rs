use std::time::{Duration, Instant};

use super::*;
use rune::{Cx, El, Env, Key, KeyEvent, Runtime, TextEdit, col, el, row};

use crate::theme::{ControlState, MacTheme};
use crate::tokens::colors::srgb_rgba;
use crate::tokens::sizes::{COMBO_BUTTON_WIDTH, ControlSize, GLOBAL_HEIGHT};

#[derive(Default)]
struct App {
    text: TextEdit,
    secret: TextEdit,
    revealed: bool,
    search: TextEdit,
    combo: TextEdit,
    combo_open: bool,
    blink: CaretBlinkState,
    clear_count: usize,
}

fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .expect("keyed element")
        .rect
}

#[test]
fn fields_clear_retains_focus_and_combo_renders() {
    fn view(s: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::dark().over_glass();
        let mut layer = Vec::new();
        let combo = MacComboBox::new("cb", &s.combo, &["Apple", "Apricot", "Banana"])
            .open(s.combo_open)
            .on_edit(|s: &mut App| &mut s.combo)
            .on_toggle(|s: &mut App| s.combo_open = !s.combo_open)
            .on_select(|s: &mut App, _, val| {
                s.combo.replace_text(val);
                s.combo_open = false;
            })
            .build_with_layer(&th, &mut layer);
        col()
            .gap(8.0)
            .child(
                MacTextField::new(&s.text)
                    .key("tf")
                    .placeholder("Name")
                    .on_edit(|s: &mut App| &mut s.text)
                    .build(&th),
            )
            .child(
                MacSecureField::new(&s.secret)
                    .key("sf")
                    .revealed(s.revealed)
                    .on_edit(|s: &mut App| &mut s.secret)
                    .on_toggle_reveal(|s: &mut App| s.revealed = !s.revealed)
                    .build(&th),
            )
            .child(
                MacSearchField::new(&s.search)
                    .key("search")
                    .field_style(SearchFieldStyle::Sidebar)
                    .caret_blink(&s.blink)
                    .on_edit(|s: &mut App| &mut s.search)
                    .on_caret_blink(|s: &mut App| &mut s.blink)
                    .on_clear(|s: &mut App, _| s.clear_count += 1)
                    .build(&th),
            )
            .child(combo)
            .children(layer)
    }

    let app = App {
        search: TextEdit::new("hello"),
        ..Default::default()
    };
    let mut rt = Runtime::new(app, view, (360.0, 320.0), Env::new(true, 1.0));
    rt.frame(0.0);

    // Sidebar SearchField honors fixed 28.0 DIP height.
    let sr = rect_of(&rt, "search");
    assert_eq!(sr[3], SIDEBAR_SEARCH_HEIGHT_DIP);

    // Clicking search clear `(×)` empties `search`, invokes `on_clear`, preserves focus,
    // and mounts the `#007AFF` GPU caret at `x = 0` inside the field.
    let cr = rect_of(&rt, "clear");
    rt.pointer_down(cr[0] + cr[2] * 0.5, cr[1] + cr[3] * 0.5);
    rt.pointer_up(cr[0] + cr[2] * 0.5, cr[1] + cr[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.search.text.is_empty());
    assert!(rt.state.search.focused);
    assert_eq!(rt.state.clear_count, 1);
    assert!(rt.state.blink.last_edit_ts().is_some());
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("caret")));

    // Clicking combo-button opens popup menu.
    let cbr = rect_of(&rt, "combo-button");
    rt.pointer_down(cbr[0] + cbr[2] * 0.5, cbr[1] + cbr[3] * 0.5);
    rt.pointer_up(cbr[0] + cbr[2] * 0.5, cbr[1] + cbr[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.combo_open);
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("cb-menu")));
}

#[test]
fn search_field_dual_stage_escape_clears_then_blurs() {
    fn view(s: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::light();
        col().padding(12.0).child(
            MacSearchField::new(&s.search)
                .key("search")
                .field_style(SearchFieldStyle::ContentAreaPill)
                .on_edit(|s: &mut App| &mut s.search)
                .build(&th),
        )
    }

    let app = App {
        search: TextEdit::new("query"),
        ..Default::default()
    };
    let mut rt = Runtime::new(app, view, (320.0, 120.0), Env::new(false, 1.0));
    rt.frame(0.0);

    let sr = rect_of(&rt, "search");
    rt.pointer_down(sr[0] + 40.0, sr[1] + sr[3] * 0.5);
    rt.pointer_up(sr[0] + 40.0, sr[1] + sr[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.search.focused);
    assert_eq!(rt.state.search.text, "query");

    // Stage 1 Escape: clears query text while keeping focus on the field.
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.search.text.is_empty());
    assert!(rt.state.search.focused);

    // Stage 2 Escape: already empty -> releases focus and unmounts caret.
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.search.focused);
    assert!(!rt.elements().iter().any(|e| e.key.as_deref() == Some("caret")));
}

#[test]
fn search_field_styles_and_toolbar_inactive_downgrade_render() {
    fn view(s: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::dark();
        col()
            .padding(16.0)
            .gap(12.0)
            .child(
                MacSearchField::new(&s.search)
                    .key("content-pill")
                    .field_style(SearchFieldStyle::ContentAreaPill)
                    .state(ControlState::Focus)
                    .build(&th),
            )
            .child(
                MacSearchField::new(&s.search)
                    .key("dialog-rect")
                    .field_style(SearchFieldStyle::DialogRoundedRect)
                    .build(&th),
            )
            .child(
                MacSearchField::new(&s.search)
                    .key("sidebar-search")
                    .field_style(SearchFieldStyle::Sidebar)
                    .build(&th),
            )
            .child(
                MacSearchField::new(&s.search)
                    .key("toolbar-active")
                    .field_style(SearchFieldStyle::ToolbarPill)
                    .window_active(true)
                    .state(ControlState::Focus)
                    .build(&th),
            )
            .child(
                MacSearchField::new(&s.search)
                    .key("toolbar-inactive")
                    .field_style(SearchFieldStyle::ToolbarPill)
                    .window_active(false)
                    .state(ControlState::Focus)
                    .build(&th),
            )
    }

    let mut rt = Runtime::new(App::default(), view, (320.0, 280.0), Env::new(true, 1.0));
    rt.frame(0.0);

    for key in ["content-pill", "dialog-rect", "toolbar-active", "toolbar-inactive"] {
        let r = rect_of(&rt, key);
        assert_eq!(r[3], 24.0, "{key} height");
    }
    assert_eq!(rect_of(&rt, "sidebar-search")[3], SIDEBAR_SEARCH_HEIGHT_DIP);

    // Toolbar active + content pill focused fields mount the independent 2pt GPU caret;
    // Toolbar inactive hides its caret and focus ring.
    let carets: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|e| e.key.as_deref() == Some("caret"))
        .collect();
    assert_eq!(carets.len(), 2);
    assert_eq!(carets[0].rect[2], CARET_WIDTH_DIP);
    let expected_h = caret_height_dip(field_text_style(ControlSize::Medium).size, 24.0);
    assert_eq!(carets[0].rect[3], expected_h);
}

#[test]
fn gpu_caret_measures_latin_digits_cjk_moves_with_arrows_and_never_appends_pipe() {
    fn view(s: &App, _: &mut Cx<App>) -> El {
        let th = MacTheme::dark();
        col().padding(16.0).child(
            MacTextField::new(&s.text)
                .key("tf-cjk")
                .width(Some(280.0))
                .caret_blink(&s.blink)
                .on_edit(|s: &mut App| &mut s.text)
                .on_caret_blink(|s: &mut App| &mut s.blink)
                .build(&th),
        )
    }

    let style = field_text_style(ControlSize::Medium);
    let sample = "Tahoe 2026 液态玻璃";
    let x0 = measure_prefix_caret_x(sample, 0, style);
    let x_latin = measure_prefix_caret_x(sample, 5, style);
    let x_digits = measure_prefix_caret_x(sample, 10, style);
    let x_cjk_mid = measure_prefix_caret_x(sample, 13, style);
    let x_end = measure_prefix_caret_x(sample, sample.chars().count(), style);
    assert_eq!(x0, 0.0);
    assert!(x_latin > 20.0);
    assert!(x_digits > x_latin + 20.0);
    assert!(x_cjk_mid > x_digits + 16.0);
    assert!(x_end > x_cjk_mid + 16.0);

    // Click-to-position midpoint hit-testing maps accurately across Latin, digits, and CJK.
    assert_eq!(hit_test_char_offset(sample, 0.0, style), 0);
    assert_eq!(hit_test_char_offset(sample, x_digits, style), 10);
    assert_eq!(hit_test_char_offset(sample, x_cjk_mid, style), 13);
    assert_eq!(hit_test_char_offset(sample, x_end + 40.0, style), sample.chars().count());

    let mut edit = TextEdit::new(sample);
    edit.focused = true;
    let app = App {
        text: edit,
        ..Default::default()
    };
    let mut rt = Runtime::new(app, view, (360.0, 120.0), Env::new(true, 1.0));
    rt.frame(0.0);

    // Verify zero fake ASCII `|` pipe character ever concatenated into text.
    assert!(!rt.state.text.text.contains('|'));
    for elem in rt.elements() {
        if let Some(lbl) = &elem.label {
            assert!(!lbl.contains('|'), "unexpected '|' in label: {lbl}");
        }
    }

    let caret_end_x = rect_of(&rt, "caret")[0];
    // Press Left arrow twice across CJK characters -> caret shifts left accurately.
    rt.key(KeyEvent::from(Key::Left));
    rt.frame(1.0 / 60.0);
    let caret_after_1_left = rect_of(&rt, "caret")[0];
    assert!(caret_after_1_left < caret_end_x - 8.0);

    rt.key(KeyEvent::from(Key::Left));
    rt.frame(1.0 / 60.0);
    let caret_after_2_left = rect_of(&rt, "caret")[0];
    assert!(caret_after_2_left < caret_after_1_left - 8.0);

    // Press Right arrow once -> caret moves back right cleanly.
    rt.key(KeyEvent::from(Key::Right));
    rt.frame(1.0 / 60.0);
    let caret_after_right = rect_of(&rt, "caret")[0];
    assert!((caret_after_right - caret_after_1_left).abs() < 0.5);

    // Click near left edge inside field -> repositions caret cleanly to start.
    let field_rect = rect_of(&rt, "tf-cjk");
    rt.pointer_down(field_rect[0] + 10.0, field_rect[1] + field_rect[3] * 0.5);
    rt.pointer_up(field_rect[0] + 10.0, field_rect[1] + field_rect[3] * 0.5);
    rt.frame(1.0 / 60.0);
    let caret_after_click = rect_of(&rt, "caret")[0];
    assert!(caret_after_click < caret_after_2_left);
    assert!(!rt.state.text.text.contains('|'));
}

#[test]
fn field_typography_510_cosine_breathing_caret_and_combo_gap_match_spec() {
    use crate::tokens::sizes::{COMBO_BUTTON_INSET, COMBO_TEXT_INSET_RIGHT};
    for sz in ControlSize::ALL {
        let st = field_text_style(sz);
        assert_eq!(st.weight, 510.0);
        assert_eq!(st.line_height, 16.0);
        let gap = (COMBO_TEXT_INSET_RIGHT.for_size(sz)
            - COMBO_BUTTON_WIDTH.for_size(sz)
            - COMBO_BUTTON_INSET.for_size(sz))
        .max(1.0);
        assert!(gap <= 2.0, "combo gap at {sz:?} = {gap}");
    }

    let t0 = Instant::now();
    let blink = CaretBlinkState::started_at(t0);
    // Solid throughout the 0.50 s post-typing hold.
    assert!(blink.is_solid_at(t0 + Duration::from_millis(499)));
    assert_eq!(blink.alpha_at(t0 + Duration::from_millis(499), false), 1.0);
    assert!(blink.needs_redraw(true, false));
    assert!(!blink.needs_redraw(false, false));

    // Smooth 1.0 s cosine breathing for dt >= 0.50 s:
    // dt = 0.50 s -> 1.00, dt = 0.75 s -> 0.53, dt = 1.00 s -> 0.06, dt = 1.50 s -> 1.00
    assert!(!blink.is_solid_at(t0 + Duration::from_millis(500)));
    assert!((blink.alpha_at(t0 + Duration::from_millis(500), false) - 1.0).abs() < 1e-5);
    assert!((blink.alpha_at(t0 + Duration::from_millis(750), false) - 0.53).abs() < 1e-4);
    assert!((blink.alpha_at(t0 + Duration::from_millis(1000), false) - 0.06).abs() < 1e-5);
    assert!((blink.alpha_at(t0 + Duration::from_millis(1500), false) - 1.0).abs() < 1e-5);

    // Deterministic `--snap` helper matches exact solid & mid-breath values.
    let solid_snap = CaretBlinkState::with_elapsed_secs(0.10);
    let mid_snap = CaretBlinkState::with_elapsed_secs(0.75);
    assert_eq!(solid_snap.alpha_at(t0, false), 1.0);
    assert!((mid_snap.alpha_at(t0, false) - 0.53).abs() < 1e-4);
    assert!(!mid_snap.needs_redraw(true, false));

    // Reduce Motion / OS blink-off / unfocused stop redraws cleanly.
    assert_eq!(blink.alpha_at(t0 + Duration::from_millis(1000), true), 1.0);
    assert_eq!(blink.next_wake_delay(t0 + Duration::from_millis(1000), true), None);
    assert_eq!(
        blink.next_wake_delay_for_focus(t0 + Duration::from_millis(750), false, false),
        None
    );
    let blink_off = blink.with_blink_enabled(false);
    assert_eq!(blink_off.alpha_at(t0 + Duration::from_millis(1000), false), 1.0);
    assert!(!blink_off.needs_redraw(true, false));
    assert_eq!(blink_off.next_wake_delay(t0 + Duration::from_millis(750), false), None);
    assert_eq!(blink.alpha_for_focus_at(t0 + Duration::from_millis(100), false, false), 0.0);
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
fn offscreen_gpu_fields_and_search_styles_visual_qa() {
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, precompiled_misses};

    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    fn build_sheet(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        let empty = TextEdit::new("");
        let filled = TextEdit::new("Value");
        let search_q = TextEdit::new("Search");
        let secret = TextEdit::new("hunter2");
        let combo_ed = TextEdit::new("Apple");

        let bg = if theme.dark {
            srgb_rgba(30, 30, 30, 1.0)
        } else {
            srgb_rgba(248, 247, 244, 1.0)
        };

        let mut tf_idle = row().gap(10.0).center_y();
        let mut tf_focus = row().gap(10.0).center_y();
        let mut tf_dis = row().gap(10.0).center_y();
        for sz in ControlSize::ALL {
            tf_idle = tf_idle.child(
                MacTextField::new(&filled)
                    .size(sz)
                    .width(Some(104.0))
                    .build(theme),
            );
            tf_focus = tf_focus.child(
                MacTextField::new(&empty)
                    .size(sz)
                    .width(Some(104.0))
                    .state(ControlState::Focus)
                    .caret_elapsed_secs(0.10)
                    .build(theme),
            );
            tf_dis = tf_dis.child(
                MacTextField::new(&filled)
                    .size(sz)
                    .width(Some(104.0))
                    .disabled(true)
                    .build(theme),
            );
        }

        let content_search = row()
            .gap(12.0)
            .center_y()
            .child(
                MacSearchField::new(&empty)
                    .field_style(SearchFieldStyle::ContentAreaPill)
                    .width(Some(160.0))
                    .build(theme),
            )
            .child(
                MacSearchField::new(&search_q)
                    .field_style(SearchFieldStyle::ContentAreaPill)
                    .width(Some(160.0))
                    .state(ControlState::Focus)
                    .caret_elapsed_secs(0.10)
                    .build(theme),
            )
            .child(
                MacSearchField::new(&search_q)
                    .field_style(SearchFieldStyle::Sidebar)
                    .width(Some(168.0))
                    .build(theme),
            );

        let toolbar_strip = row()
            .w_full()
            .h(56.0)
            .radius(12.0)
            .px(12.0)
            .gap(12.0)
            .center_y()
            .child(
                row()
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .clip_rounded(12.0)
                    .child(el().w(140.0).h_full().fill(srgb_rgba(248, 247, 244, 1.0)))
                    .child(el().w(140.0).h_full().fill(srgb_rgba(0, 136, 255, 1.0)))
                    .child(el().w(140.0).h_full().fill(srgb_rgba(255, 56, 60, 1.0)))
                    .child(el().grow(1.0).h_full().fill(srgb_rgba(24, 26, 32, 1.0))),
            )
            .child(
                MacSearchField::new(&empty)
                    .field_style(SearchFieldStyle::ToolbarPill)
                    .width(Some(130.0))
                    .build(theme),
            )
            .child(
                MacSearchField::new(&empty)
                    .field_style(SearchFieldStyle::ToolbarPill)
                    .width(Some(130.0))
                    .state(ControlState::Focus)
                    .caret_elapsed_secs(0.75)
                    .build(theme),
            )
            .child(
                MacSearchField::new(&search_q)
                    .field_style(SearchFieldStyle::ToolbarPill)
                    .width(Some(130.0))
                    .window_active(false)
                    .build(theme),
            )
            .child(
                MacSearchField::new(&search_q)
                    .field_style(SearchFieldStyle::ToolbarPill)
                    .width(Some(130.0))
                    .disabled(true)
                    .build(theme),
            );

        let extras = row()
            .gap(12.0)
            .center_y()
            .child(MacSecureField::new(&secret).width(Some(160.0)).build(theme))
            .child(
                MacTextField::new(&filled)
                    .width(Some(140.0))
                    .invalid(true)
                    .state(ControlState::Focus)
                    .caret_elapsed_secs(0.10)
                    .build(theme),
            )
            .child(
                MacComboBox::new("cb-qa", &combo_ed, &["Apple", "Banana"])
                    .width(Some(140.0))
                    .build(theme),
            )
            .child(
                MacComboBox::new("cb-qa-dis", &combo_ed, &["Apple", "Banana"])
                    .width(Some(140.0))
                    .disabled(true)
                    .build(theme),
            );

        col()
            .w_full()
            .h_full()
            .fill(bg)
            .padding(16.0)
            .gap(14.0)
            .child(tf_idle)
            .child(tf_focus)
            .child(tf_dis)
            .child(content_search)
            .child(toolbar_strip)
            .child(extras)
    }

    let (w_pt, h_pt, scale) = (640.0, 340.0, 2.0_f32);
    let (pw, ph) = ((w_pt * scale) as u32, (h_pt * scale) as u32);
    let off = Offscreen::new(&gpu.device, pw, ph);

    for (name, theme) in [
        ("b3b_fields_light.png", MacTheme::light()),
        ("b3b_fields_dark.png", MacTheme::dark()),
        (
            "b3b_fields_dark_rt.png",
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

#[test]
fn offscreen_gpu_three_state_backing_and_breathing_caret_pixels() {
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};

    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    fn build_demo(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        let rest_ed = TextEdit::new("Rest Input");
        let hover_ed = TextEdit::new("Hover Input");
        let mut solid_ed = TextEdit::new("Tahoe 2026");
        solid_ed.set_caret(solid_ed.text.len());
        let mut breath_ed = TextEdit::new("Tahoe 2026");
        breath_ed.set_caret(breath_ed.text.len());
        let search_ed = TextEdit::new("Liquid");

        let stripes = el()
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .linear_gradient(
                0.785,
                [
                    (0.00, srgb_rgba(255, 59, 48, 1.0)),
                    (0.25, srgb_rgba(255, 204, 0, 1.0)),
                    (0.50, srgb_rgba(52, 199, 89, 1.0)),
                    (0.75, srgb_rgba(0, 122, 255, 1.0)),
                    (1.00, srgb_rgba(175, 82, 222, 1.0)),
                ],
            );

        el().w_full()
            .h_full()
            .child(stripes)
            .child(
                col()
                    .w_full()
                    .h_full()
                    .padding(18.0)
                    .gap(16.0)
                    .child(
                        row()
                            .gap(16.0)
                            .center_y()
                            .child(
                                MacTextField::new(&rest_ed)
                                    .key("qa-rest")
                                    .size(ControlSize::Large)
                                    .width(Some(200.0))
                                    .state(ControlState::Rest)
                                    .build(theme),
                            )
                            .child(
                                MacTextField::new(&hover_ed)
                                    .key("qa-hover")
                                    .size(ControlSize::Large)
                                    .width(Some(200.0))
                                    .state(ControlState::Hover)
                                    .build(theme),
                            ),
                    )
                    .child(
                        row()
                            .gap(16.0)
                            .center_y()
                            .child(
                                MacTextField::new(&solid_ed)
                                    .key("qa-focus-solid")
                                    .size(ControlSize::Large)
                                    .width(Some(200.0))
                                    .state(ControlState::Focus)
                                    .caret_elapsed_secs(0.10)
                                    .build(theme),
                            )
                            .child(
                                MacTextField::new(&breath_ed)
                                    .key("qa-focus-breath")
                                    .size(ControlSize::Large)
                                    .width(Some(200.0))
                                    .state(ControlState::Focus)
                                    .caret_elapsed_secs(0.75)
                                    .build(theme),
                            ),
                    )
                    .child(
                        MacSearchField::new(&search_ed)
                            .key("qa-sidebar-search")
                            .field_style(SearchFieldStyle::Sidebar)
                            .width(Some(200.0))
                            .state(ControlState::Focus)
                            .caret_elapsed_secs(0.10)
                            .build(theme),
                    ),
            )
    }

    let (w_pt, h_pt, scale) = (460.0, 180.0, 2.0_f32);
    let (pw, ph) = ((w_pt * scale) as u32, (h_pt * scale) as u32);
    let off = Offscreen::new(&gpu.device, pw, ph);

    let sample_rgba = |buf: &[u8], x_pt: f32, y_pt: f32| -> [u8; 4] {
        let px = ((x_pt * scale).round() as u32).min(pw - 1);
        let py = ((y_pt * scale).round() as u32).min(ph - 1);
        let idx = ((py * pw + px) * 4) as usize;
        [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
    };

    for (name, theme) in [
        ("module6_inputs_dark.png", MacTheme::dark()),
        ("module6_inputs_light.png", MacTheme::light()),
    ] {
        let mut rt = Runtime::new(theme, build_demo, (w_pt, h_pt), Env::new(theme.dark, scale));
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

        if let Ok(dir) = std::env::var("MACOS_KIT_INPUT_QA_DIR") {
            let path = std::path::PathBuf::from(dir).join(name);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(file) = std::fs::File::create(&path) {
                let writer = std::io::BufWriter::new(file);
                let mut enc = png::Encoder::new(writer, pw, ph);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                if let Ok(mut pw_enc) = enc.write_header() {
                    let _ = pw_enc.write_image_data(&rgba);
                }
            }
        }

        // Locate solid vs mid-breath carets in rendered scene and verify `#007AFF` blue dominance
        // plus lower blue contrast in mid-breath (`dt = 0.75s`) vs solid (`dt = 0.10s`).
        let carets: Vec<[f32; 4]> = rt
            .elements()
            .into_iter()
            .filter(|e| e.key.as_deref() == Some("caret"))
            .map(|e| e.rect)
            .collect();
        assert_eq!(carets.len(), 3, "solid + mid-breath + focused sidebar search carets");

        let c_solid = sample_rgba(
            &rgba,
            carets[0][0] + carets[0][2] * 0.5,
            carets[0][1] + carets[0][3] * 0.5,
        );
        let c_breath = sample_rgba(
            &rgba,
            carets[1][0] + carets[1][2] * 0.5,
            carets[1][1] + carets[1][3] * 0.5,
        );
        assert!(
            c_solid[2] > c_solid[0].saturating_add(60),
            "{name}: solid caret must be #007AFF accent blue (not white), got {c_solid:?}"
        );
        if theme.dark {
            assert!(
                c_solid[2] > c_breath[2],
                "{name}: mid-breath caret should have lower blue intensity than solid: solid={c_solid:?}, breath={c_breath:?}"
            );
        } else {
            // Over white light-mode focused surface, solid #007AFF has lower R than blended mid-breath.
            assert!(
                c_solid[0] < c_breath[0],
                "{name}: mid-breath caret should blend lighter over white than solid: solid={c_solid:?}, breath={c_breath:?}"
            );
        }
    }
}

#[test]
fn caret_metrics_collinear_with_midline_across_all_control_sizes() {
    for sz in ControlSize::ALL {
        let h = GLOBAL_HEIGHT.for_size(sz);
        let st = field_text_style(sz);
        let expected_ch = (st.size * CARET_HEIGHT_FONT_RATIO)
            .round()
            .clamp(8.0, (h - 2.0).max(8.0));
        let ch = caret_height_dip(st.size, h);
        assert_eq!(ch, expected_ch, "caret height at {sz:?}");
        let cy = caret_y_dip(0.0, h, ch);
        let expected_cy = (h * 0.5 - ch * 0.5).round().max(0.0);
        assert_eq!(cy, expected_cy, "caret top Y at {sz:?}");
        let caret_mid = cy + ch * 0.5;
        assert!(
            (caret_mid - h * 0.5).abs() <= 0.5 + 1e-4,
            "caret center {caret_mid} off midline {} at {sz:?}",
            h * 0.5
        );
    }
    // Medium (24 DIP, 13pt) & Sidebar/Large (28 DIP, 13pt): exact integer symmetric bounds.
    assert_eq!(caret_height_dip(13.0, 24.0), 16.0);
    assert_eq!(caret_y_dip(0.0, 24.0, 16.0), 4.0);
    assert_eq!(caret_height_dip(13.0, 28.0), 16.0);
    assert_eq!(caret_y_dip(0.0, 28.0, 16.0), 6.0);
}

#[test]
fn offscreen_gpu_single_line_optical_alignment_and_single_combo_focus_frame() {
    use crate::controls::MacPopUpButton;
    use crate::tokens::typography::{MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS};
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};

    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    fn build_probe(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        let empty = TextEdit::new("");
        let combo_ed = TextEdit::new("Data Table");
        let mut text_ed = TextEdit::new("Liquid Glass Studio");
        text_ed.set_caret(text_ed.text.len());
        let mut zh_ed = TextEdit::new("搜索笔记…");
        zh_ed.set_caret(zh_ed.text.len());
        col()
            .w_full()
            .h_full()
            .fill(srgb_rgba(24, 24, 28, 1.0))
            .padding(20.0)
            .gap(16.0)
            .child(
                MacSearchField::new(&empty)
                    .key("p-sidebar-ph")
                    .field_style(SearchFieldStyle::Sidebar)
                    .width(Some(220.0))
                    .placeholder("搜索全部 10 个页面...")
                    .state(ControlState::Focus)
                    .caret_elapsed_secs(0.10)
                    .build(theme),
            )
            .child(
                MacSearchField::new(&empty)
                    .key("p-notes-ph")
                    .field_style(SearchFieldStyle::ContentAreaPill)
                    .width(Some(220.0))
                    .placeholder("搜索笔记...")
                    .state(ControlState::Focus)
                    .caret_elapsed_secs(0.10)
                    .build(theme),
            )
            .child(
                MacSearchField::new(&zh_ed)
                    .key("p-notes-val")
                    .field_style(SearchFieldStyle::ContentAreaPill)
                    .width(Some(220.0))
                    .state(ControlState::Focus)
                    .caret_elapsed_secs(0.10)
                    .build(theme),
            )
            .child(
                MacComboBox::new("p-combo", &combo_ed, &["Data Table"])
                    .width(Some(220.0))
                    .state(ControlState::Focus)
                    .caret_elapsed_secs(0.10)
                    .build(theme),
            )
            .child(
                MacTextField::new(&text_ed)
                    .key("p-text")
                    .width(Some(220.0))
                    .state(ControlState::Focus)
                    .caret_elapsed_secs(0.10)
                    .build(theme),
            )
            .child(
                MacPopUpButton::new("p-popup", &["Matte Opaque", "Automatic"], Some(0))
                    .width(220.0)
                    .state(ControlState::Rest)
                    .build(theme),
            )
    }

    for scale in [1.0_f32, 1.25_f32, 1.5_f32, 2.0_f32] {
        let (w_pt, h_pt) = (280.0_f32, 310.0_f32);
        let (pw, ph) = ((w_pt * scale) as u32, (h_pt * scale) as u32);
        let off = Offscreen::new(&gpu.device, pw, ph);
        let theme = MacTheme::dark().with_dpi_scale(scale);
        let mut rt = Runtime::new(theme, build_probe, (w_pt, h_pt), Env::new(true, scale));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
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

        let elems = rt.elements();

        // Verify ASCII `...` placeholder was normalized to typographic `…` (U+2026).
        assert!(
            elems.iter().any(|e| e.label.as_deref() == Some("搜索全部 10 个页面…")),
            "placeholder ellipsis must normalize to U+2026"
        );

        // Verify ComboBox has a single outer focus frame, 1px vertical inner divider, and
        // ZERO secondary inner blue focus border around `[⌄]`.
        let combo_r = elems
            .iter()
            .find(|e| e.key.as_deref() == Some("p-combo"))
            .unwrap()
            .rect;
        let div_r = elems
            .iter()
            .find(|e| e.key.as_deref() == Some("combo-divider"))
            .unwrap()
            .rect;
        let btn_r = elems
            .iter()
            .find(|e| e.key.as_deref() == Some("combo-button"))
            .unwrap()
            .rect;
        assert!(
            (div_r[2] - 1.0).abs() < 0.1,
            "combo divider must be 1 DIP wide: {div_r:?}"
        );
        let combo_mid_y = combo_r[1] + combo_r[3] * 0.5;
        assert!(
            ((btn_r[1] + btn_r[3] * 0.5) - combo_mid_y).abs() < 0.1,
            "combo-button center must align with combo midline"
        );
        let inner_btn_x = ((btn_r[0] + 4.0) * scale).round() as u32;
        let inner_btn_y = ((btn_r[1] + 1.5) * scale).round() as u32;
        let b_idx = ((inner_btn_y * pw + inner_btn_x) * 4) as usize;
        let btn_top_px = [rgba[b_idx], rgba[b_idx + 1], rgba[b_idx + 2]];
        assert!(
            btn_top_px[2] <= btn_top_px[0].saturating_add(45),
            "scale={scale}: combo-button must NOT have an inner blue focus border, got RGB {btn_top_px:?}"
        );

        // Verify 4-element collinearity (magnifier, caret, text ink, clear button) in p-notes-val.
        let notes_r = elems
            .iter()
            .find(|e| e.key.as_deref() == Some("p-notes-val"))
            .unwrap()
            .rect;
        let notes_mid = notes_r[1] + notes_r[3] * 0.5;
        let mag_r = elems
            .iter()
            .filter(|e| e.key.as_deref() == Some("magnifier-slot"))
            .find(|e| (e.rect[1] - notes_r[1]).abs() < notes_r[3])
            .unwrap()
            .rect;
        let caret_r = elems
            .iter()
            .filter(|e| e.key.as_deref() == Some("caret"))
            .find(|e| (e.rect[1] - notes_r[1]).abs() < notes_r[3])
            .unwrap()
            .rect;
        let clr_r = elems
            .iter()
            .find(|e| e.key.as_deref() == Some("clear"))
            .unwrap()
            .rect;
        assert!(((mag_r[1] + mag_r[3] * 0.5) - notes_mid).abs() <= 0.5);
        assert!(((caret_r[1] + caret_r[3] * 0.5) - notes_mid).abs() <= 0.5);
        assert!(((clr_r[1] + clr_r[3] * 0.5) - notes_mid).abs() <= 0.5);

        // Verify rasterized ink bounds satisfy |top_gap - bottom_gap| <= 1 px at every DPI scale.
        for (key, x_start_dip, x_end_dip) in [
            ("p-sidebar-ph", 30.0_f32, 160.0_f32),
            ("p-notes-ph", 30.0_f32, 140.0_f32),
            ("p-notes-val", 30.0_f32, 140.0_f32),
            ("p-combo", 10.0_f32, 120.0_f32),
        ] {
            let r = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap()
                .rect;
            let y0_px = (r[1] * scale).round() as u32;
            let y1_px = ((r[1] + r[3]) * scale).round() as u32;
            let bg_x = ((r[0] + r[2] - 40.0) * scale).round() as u32;
            let bg_y = ((r[1] + r[3] * 0.5) * scale).round() as u32;
            let bg_idx = ((bg_y * pw + bg_x) * 4) as usize;
            let bg = [rgba[bg_idx], rgba[bg_idx + 1], rgba[bg_idx + 2]];

            let tx0 = ((r[0] + x_start_dip) * scale).round() as u32;
            let tx1 = ((r[0] + x_end_dip) * scale).round() as u32;
            let inner_y0 = y0_px + (1.0 * scale).round() as u32;
            let inner_y1 = y1_px - (1.0 * scale).round() as u32;
            let mut min_y = u32::MAX;
            let mut max_y = 0u32;
            for py in (inner_y0 + 1)..(inner_y1 - 1) {
                for px in tx0..tx1 {
                    let idx = ((py * pw + px) * 4) as usize;
                    let dr = (rgba[idx] as i32 - bg[0] as i32).abs();
                    let dg = (rgba[idx + 1] as i32 - bg[1] as i32).abs();
                    let db = (rgba[idx + 2] as i32 - bg[2] as i32).abs();
                    if dr.max(dg).max(db) > 22 && !(rgba[idx + 2] > rgba[idx].saturating_add(45))
                    {
                        min_y = min_y.min(py);
                        max_y = max_y.max(py);
                    }
                }
            }
            assert!(min_y <= max_y, "{key} at scale={scale}: no ink pixels detected");
            let top_gap = min_y as f32 - inner_y0 as f32;
            let bot_gap = (inner_y1 as f32 - 1.0) - max_y as f32;
            assert!(
                (top_gap - bot_gap).abs() <= 1.0,
                "{key} at scale={scale}: |top_gap({top_gap}) - bot_gap({bot_gap})| > 1.0 px"
            );
        }
    }
}
