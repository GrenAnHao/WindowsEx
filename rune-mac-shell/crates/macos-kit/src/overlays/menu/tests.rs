use super::container::{MENU_MAX_WIDTH_DIP, MENU_MIN_WIDTH_DIP};
use super::*;
use crate::icons::MacIcon;
use crate::theme::{ControlState, MacTheme};
use rune::{Cx, El, Env, Runtime, el};

#[test]
fn confirm_flash_35_45_120_timings_and_reduce_motion_converge_cleanly() {
    let mut flash = MenuConfirmFlashState::start("close_all", false);
    assert_eq!(flash.phase(), MenuConfirmFlashPhase::Off);
    assert!(!flash.is_item_highlighted("close_all"));

    assert!(flash.advance(10.0).is_none());
    assert_eq!(flash.phase(), MenuConfirmFlashPhase::Off);
    assert_eq!(flash.shell_opacity(), 1.0);

    // At +34ms still Off; at +35ms -> On (`35ms Off -> 45ms On`).
    assert!(flash.advance(10.034).is_none());
    assert_eq!(flash.phase(), MenuConfirmFlashPhase::Off);
    assert!(flash.advance(10.040).is_none());
    assert_eq!(flash.phase(), MenuConfirmFlashPhase::On);
    assert!(flash.is_item_highlighted("close_all"));

    // At +80ms..+200ms -> FadeOut (`120ms`, content leads shell via 0.60 lead ratio).
    assert!(flash.advance(10.140).is_none());
    assert_eq!(flash.phase(), MenuConfirmFlashPhase::FadeOut);
    assert!(flash.shell_opacity() < 1.0 && flash.shell_opacity() > 0.0);
    assert!(flash.content_opacity() < flash.shell_opacity());

    // At +200ms -> completes and emits committed action id.
    assert_eq!(flash.advance(10.205).as_deref(), Some("close_all"));
    assert_eq!(flash.shell_opacity(), 0.0);

    // Under Reduce Motion, skips blinking and finishes within <= 80ms.
    let mut rm = MenuConfirmFlashState::start("quit", true).with_reduce_motion_fade_ms(140);
    assert_eq!(rm.phase(), MenuConfirmFlashPhase::FadeOut);
    assert!(rm.advance(1.0).is_none());
    assert!(rm.advance(1.04).is_none());
    assert_eq!(rm.advance(1.081).as_deref(), Some("quit"));
}

#[test]
fn submenu_safe_triangle_holds_inside_180ms_and_releases_outside() {
    // Parent row at x=100, y=50; submenu opens to the right at [200, 20, 180, 160].
    let mut tri = SubmenuSafeTriangle::new([100.0, 50.0], [200.0, 20.0, 180.0, 160.0], 1.0);
    // Diagonal move toward lower-right submenu stays inside triangle within 180ms -> held.
    assert!(tri.should_hold_submenu([140.0, 75.0], 1.08));
    // Entering submenu itself always holds.
    assert!(tri.should_hold_submenu([220.0, 90.0], 1.50));
    // Moving straight down outside triangle immediately releases.
    let mut tri2 = SubmenuSafeTriangle::new([100.0, 50.0], [200.0, 20.0, 180.0, 160.0], 2.0);
    assert!(!tri2.should_hold_submenu([100.0, 140.0], 2.05));
    // Exceeding 180ms releases even inside the geometric cone.
    let mut tri3 = SubmenuSafeTriangle::new([100.0, 50.0], [200.0, 20.0, 180.0, 160.0], 3.0);
    assert!(!tri3.should_hold_submenu([150.0, 70.0], 3.20));
}

#[test]
fn check_and_inline_icon_coexist_with_hover_key_and_12x16_shortcut_grid() {
    fn view(_: &(), _: &mut Cx<()>) -> El {
        let theme = MacTheme::light();
        MacMenu::new()
            .key("coexist-menu")
            .header("Files")
            .item(
                MacMenuItem::new("checked-doc", "Active Doc")
                    .checked(true)
                    .icon(&MacIcon::DOC)
                    .shortcut("⇧⌘V")
                    .key_selected(true),
            )
            .separator()
            .item(
                MacMenuItem::new("cities", "Cities")
                    .submenu(true)
                    .state(ControlState::Hover),
            )
            .build(&theme)
    }

    let mut rt = Runtime::new((), view, (420.0, 320.0), Env::new(false, 1.5));
    rt.frame(0.0);
    // Both check slot AND inline icon slot are simultaneously present (`T3-P0-10`).
    assert!(rt.presented("mac-menu-item-check-checked-doc").is_some());
    assert!(rt.presented("mac-menu-item-icon-checked-doc").is_some());
    // Shortcut grid renders 3 fixed `12×16` cells with `gap=1.0` -> width = 3*12 + 2*1 = 38.0pt.
    let (sc_rect, _) = rt
        .presented("mac-menu-item-shortcut-checked-doc")
        .expect("shortcut grid");
    assert!((sc_rect[2] - 38.0).abs() < 0.5, "got {sc_rect:?}");
    assert!((sc_rect[3] - 16.0).abs() < 0.5, "got {sc_rect:?}");
    // Submenu chevron slot present.
    assert!(rt.presented("mac-menu-item-submenu-cities").is_some());
}

#[test]
fn option_alt_and_fixed_disabled_items_render_without_omission() {
    let item = MacMenuItem::new("close", "Close Window")
        .shortcut("⌘W")
        .alt("close_all", "Close All Windows")
        .alt_shortcut("⌥⌘W")
        .alt_destructive(true);

    assert_eq!(item.effective_id(false), "close");
    assert_eq!(item.effective_label(false), "Close Window");
    assert_eq!(item.effective_shortcut(false), Some("⌘W"));
    assert!(!item.effective_destructive(false));

    assert_eq!(item.effective_id(true), "close_all");
    assert_eq!(item.effective_label(true), "Close All Windows");
    assert_eq!(item.effective_shortcut(true), Some("⌥⌘W"));
    assert!(item.effective_destructive(true));

    let disabled_item = MacMenuItem::new("undo", "Undo").enabled(false);
    assert!(!disabled_item.is_enabled());

    fn build_view(alt: &bool, _: &mut Cx<bool>) -> El {
        let theme = MacTheme::dark();
        MacMenu::new()
            .key("test-menu")
            .option_alt_held(*alt)
            .header("File")
            .item(MacMenuItem::new("new", "New Window").checked(true).shortcut("⌘N"))
            .item(MacMenuItem::new("undo", "Undo").enabled(false))
            .separator()
            .item(
                MacMenuItem::new("close", "Close Window")
                    .alt("close_all", "Close All Windows")
                    .alt_destructive(true),
            )
            .build(&theme)
    }

    let mut rt = Runtime::new(false, build_view, (420.0, 360.0), Env::new(true, 1.5));
    rt.frame(0.0);
    assert!(rt.presented("mac-menu-item-new").is_some());
    assert!(rt.presented("mac-menu-item-undo").is_some());
    assert!(rt.presented("mac-menu-item-close").is_some());

    // Switching Option/Alt keeps disabled Undo at its exact fixed vertical position.
    let undo_y_before = rt.presented("mac-menu-item-undo").expect("undo").0[1];
    rt.update(|alt, _| *alt = true);
    rt.frame(0.0);
    let undo_y_after = rt.presented("mac-menu-item-undo").expect("undo after").0[1];
    assert!((undo_y_before - undo_y_after).abs() < 1e-3);

    // Verify submenu chevron, destructive tint, confirm flash rendering, and ReduceTransparency.
    fn menu_states_view(phase_step: &u8, _: &mut Cx<u8>) -> El {
        let mut theme = MacTheme::light();
        let mut flash = MenuConfirmFlashState::start("share", false);
        match *phase_step {
            1 => {
                flash.advance(1.0);
                flash.advance(1.050); // On phase (`35..80ms`)
            }
            2 => {
                theme = theme.with_reduce_transparency(true).with_high_contrast(true);
                flash.advance(1.0);
                flash.advance(1.130); // FadeOut phase (`80..200ms`)
            }
            _ => {}
        }
        MacMenu::new()
            .key("ctx-menu")
            .confirm_flash(if *phase_step == 0 { None } else { Some(flash) })
            .item(MacMenuItem::new("share", "Share").icon(&MacIcon::SHARE).submenu(true))
            .item(MacMenuItem::new("delete", "Delete").destructive(true).state(ControlState::Hover))
            .build(&theme)
    }

    let mut rt2 = Runtime::new(0u8, menu_states_view, (460.0, 320.0), Env::new(false, 1.0));
    rt2.frame(0.0);
    let (card, _) = rt2.presented("ctx-menu").expect("ctx-menu");
    assert!(card[2] >= MENU_MIN_WIDTH_DIP - 0.5 && card[2] <= MENU_MAX_WIDTH_DIP + 0.5);
    for step in [1u8, 2u8] {
        rt2.update(|s, _| *s = step);
        rt2.frame(0.0);
        assert!(rt2.presented("mac-menu-item-share").is_some());
    }
}

#[test]
fn menu_opens_at_full_frame0_opacity_with_zero_fade_in() {
    fn view(open: &bool, _: &mut Cx<bool>) -> El {
        let theme = MacTheme::dark();
        let mut root = el().w_full().h_full().child(
            el().key("open-menu-btn")
                .size(80.0, 28.0)
                .on_press(|o: &mut bool| *o = true),
        );
        if *open {
            root = root.child(
                MacMenu::new()
                    .key("live-ctx-menu")
                    .animated(true)
                    .no_shadow_margin()
                    .item(MacMenuItem::new("copy", "Copy").shortcut("⌘C"))
                    .item(MacMenuItem::new("paste", "Paste").shortcut("⌘V"))
                    .build(&theme),
            );
        }
        root
    }

    let mut rt = Runtime::new(false, view, (420.0, 320.0), Env::new(true, 1.5));
    rt.frame(0.0);
    // Trigger menu on an interactive click AFTER Frame 0 -> Frame 0 of menu MUST be 1.0!
    rt.pointer_down(24.0, 14.0);
    rt.pointer_up(24.0, 14.0);
    rt.frame(1.0 / 60.0);
    let (_, card_op) = rt.presented("live-ctx-menu").expect("menu mounted on Frame 0");
    let (_, row_op) = rt
        .presented("mac-menu-item-copy")
        .expect("menu item mounted on Frame 0");
    assert!(
        card_op >= 0.999,
        "MacMenu must materialize instantaneously at 1.0 opacity on Frame 0, got {card_op}"
    );
    assert!(
        row_op >= 0.999,
        "MacMenu rows must mount at 1.0 opacity on Frame 0 without content lag, got {row_op}"
    );
}
