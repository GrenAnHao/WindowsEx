use shell_compositor::{InteractiveHitRegions, RectPx};
use shell_ui::{
    MENUBAR_HEIGHT_DIP, MenuBarPopoverTrigger, MenuBarTriggerKind, hit_test_menubar_trigger_dip,
    menubar::{
        hit_test_menubar_trigger_dip_for_monitor, menubar_trigger_rects_dip,
        menubar_trigger_rects_dip_for_monitor,
    },
};
use shell_win32::MenuSessionTrigger;

pub(super) fn menubar_trigger_to_session(
    trigger: MenuBarPopoverTrigger,
) -> Option<(MenuBarPopoverTrigger, MenuSessionTrigger)> {
    let fsm_trig = match trigger.kind() {
        MenuBarTriggerKind::AppleMenu => MenuSessionTrigger::Apple,
        MenuBarTriggerKind::WindowMenu => MenuSessionTrigger::Window,
        MenuBarTriggerKind::WorkspaceMenu => MenuSessionTrigger::Workspace,
        MenuBarTriggerKind::Widgets => MenuSessionTrigger::Widgets,
        MenuBarTriggerKind::Settings => MenuSessionTrigger::Settings,
        MenuBarTriggerKind::Network => MenuSessionTrigger::Network,
        MenuBarTriggerKind::Battery => MenuSessionTrigger::Battery,
        MenuBarTriggerKind::ControlCenter => MenuSessionTrigger::ControlCenter,
        MenuBarTriggerKind::Clock => MenuSessionTrigger::NotificationCenter,
    };
    Some((trigger, fsm_trig))
}

pub(super) fn trigger_rects_for_monitor(
    monitor_id: isize,
    is_primary: bool,
    kind: MenuBarTriggerKind,
) -> Vec<[f32; 4]> {
    let rects = menubar_trigger_rects_dip_for_monitor(monitor_id, kind, f32::NAN);
    if rects.is_empty() && is_primary {
        menubar_trigger_rects_dip(kind, f32::NAN)
    } else {
        rects
    }
}

pub(super) fn hit_test_trigger_for_monitor(
    monitor_id: isize,
    is_primary: bool,
    x_dip: f32,
    y_dip: f32,
) -> Option<MenuBarPopoverTrigger> {
    hit_test_menubar_trigger_dip_for_monitor(monitor_id, x_dip, y_dip).or_else(|| {
        if is_primary {
            hit_test_menubar_trigger_dip(x_dip, y_dip)
        } else {
            None
        }
    })
}

pub(super) fn sync_menubar_title_capture_regions_for_monitor(
    regions: &InteractiveHitRegions,
    monitor_id: isize,
    is_primary: bool,
    scale: f32,
) {
    let mut rects = Vec::with_capacity(8);
    for kind in [
        MenuBarTriggerKind::AppleMenu,
        MenuBarTriggerKind::WindowMenu,
        MenuBarTriggerKind::WorkspaceMenu,
        MenuBarTriggerKind::Widgets,
        MenuBarTriggerKind::Settings,
        MenuBarTriggerKind::Network,
        MenuBarTriggerKind::Battery,
        MenuBarTriggerKind::ControlCenter,
    ] {
        for r in trigger_rects_for_monitor(monitor_id, is_primary, kind) {
            rects.push(RectPx::from_dip(r[0], r[1], r[2], r[3], scale));
        }
    }
    regions.set_regions(&rects);
}

pub(super) fn is_cursor_inside_menubar_volume_dip_for_monitor(
    monitor_id: isize,
    is_primary: bool,
    x_dip: f32,
    y_dip: f32,
) -> bool {
    if !(0.0..=MENUBAR_HEIGHT_DIP).contains(&y_dip) {
        return false;
    }
    let cc_rects =
        trigger_rects_for_monitor(monitor_id, is_primary, MenuBarTriggerKind::ControlCenter);
    if let Some(vol_r) = cc_rects.first() {
        return x_dip >= vol_r[0]
            && x_dip <= vol_r[0] + vol_r[2]
            && y_dip >= vol_r[1]
            && y_dip <= vol_r[1] + vol_r[3];
    }
    false
}
