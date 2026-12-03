use shell_compositor::{PopoverAnchor, RectPx};
use shell_ui::{MENUBAR_HEIGHT_DIP, MenuBarTriggerKind};
use shell_win32::{PopoverToggleDecision, decide_toggle_transition};

use super::controller::build_popover_dismiss_target;
use shell_win32::HOVER_SWITCH_CLICK_GRACE_MS;

use crate::layout::compute_shell_layout;

use super::*;

#[test]
fn toggle_transition_matches_active_trigger_and_switches_cleanly() {
    let apple = ActivePopoverSource::MenuBar(MenuBarTriggerKind::AppleMenu);
    let window = ActivePopoverSource::MenuBar(MenuBarTriggerKind::WindowMenu);
    let dock_edge = ActivePopoverSource::DockApp("edge".to_string());

    assert_eq!(
        decide_toggle_transition(None, &apple, None),
        PopoverToggleDecision::Open
    );
    assert_eq!(
        decide_toggle_transition(Some(&apple), &apple, None),
        PopoverToggleDecision::ToggleOff
    );
    assert_eq!(
        decide_toggle_transition(Some(&apple), &window, None),
        PopoverToggleDecision::Open
    );
    // Clicking a trigger immediately after Hover-to-Switch (including Rune's synthetic
    // pointer_move -> pointer_down on click) keeps the switched menu open instead of
    // immediately toggling it closed.
    assert_eq!(
        decide_toggle_transition(Some(&apple), &apple, Some(0)),
        PopoverToggleDecision::KeepOpenAfterHoverSwitch
    );
    assert_eq!(
        decide_toggle_transition(Some(&apple), &apple, Some(HOVER_SWITCH_CLICK_GRACE_MS)),
        PopoverToggleDecision::KeepOpenAfterHoverSwitch
    );
    assert_eq!(
        decide_toggle_transition(
            Some(&apple),
            &apple,
            Some(HOVER_SWITCH_CLICK_GRACE_MS + 1)
        ),
        PopoverToggleDecision::ToggleOff
    );
    assert_eq!(
        decide_toggle_transition(Some(&dock_edge), &dock_edge, None),
        PopoverToggleDecision::ToggleOff
    );
    assert!(dock_edge.is_dock_popover());
    assert!(ActivePopoverSource::DockRecycleBin.is_dock_popover());
    assert!(!apple.is_dock_popover());
}

#[test]
fn dismiss_target_derives_tight_trigger_rects_for_menubar_and_dock() {
    let layout = compute_shell_layout((0, 0), (1920, 1080), 1.5);
    let pop_rect = RectPx::new(100, 42, 360, 320);

    let mb_target = build_popover_dismiss_target(
        0,
        pop_rect,
        &ActivePopoverSource::MenuBar(MenuBarTriggerKind::WindowMenu),
        PopoverAnchor::BelowMenuBar {
            anchor_x_dip: 140.0,
            menubar_height_dip: MENUBAR_HEIGHT_DIP,
        },
        0,
        0,
        layout,
        1.5,
    );
    let (resolved_pop, resolved_triggers) = mb_target.resolve_physical_rects();
    assert_eq!(resolved_pop, pop_rect);
    assert_eq!(resolved_triggers.len(), 1);
    // Must NOT blanket the entire 1920px MenuBar width — strictly bounded to the trigger!
    assert!(resolved_triggers[0].width() < 200);

    let dock_target = build_popover_dismiss_target(
        0,
        RectPx::new(600, 700, 860, 940),
        &ActivePopoverSource::DockApp("terminal".to_string()),
        PopoverAnchor::AboveDock {
            anchor_x_dip: 500.0,
            dock_top_y_dip: layout.dock_top_y_dip(),
        },
        0,
        0,
        layout,
        1.5,
    );
    let (_, dock_triggers) = dock_target.resolve_physical_rects();
    assert_eq!(dock_triggers.len(), 1);
    // Centered around x = 500 * 1.5 = 750 px.
    assert!(dock_triggers[0].contains(750, 1050));
    assert!(!dock_triggers[0].contains(200, 1050));
}

#[test]
fn cursor_within_tray_icon_checks_dip_bounds_at_fractional_scale() {
    // anchor_x_dip = 1000.0, scale = 1.5, menubar at (0, 0) -> center x = 1500px, half-width = 13 DIP = 19.5px
    assert!(cursor_within_tray_icon((1500, 21), (0, 0), 1.5, 1000.0));
    assert!(cursor_within_tray_icon((1518, 0), (0, 0), 1.5, 1000.0));
    // Outside horizontally (moved to volume pill)
    assert!(!cursor_within_tray_icon((1540, 21), (0, 0), 1.5, 1000.0));
    // Outside vertically (below 28 DIP = 42px)
    assert!(!cursor_within_tray_icon((1500, 45), (0, 0), 1.5, 1000.0));
}
