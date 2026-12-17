use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{OnceLock, RwLock};

use rune::El;

use crate::state::{MenuBarPopoverTrigger, MenuBarState, MenuBarTriggerKind};
use crate::tokens::MENUBAR_HEIGHT_DIP;

/// Tracks whether the current MenuBar primary press cycle already consumed a Toggle-Off on
/// `WM_LBUTTONDOWN`, ensuring any subsequent `WM_LBUTTONUP` in the same cycle is ignored.
static MENUBAR_CONSUMED_TOGGLE: AtomicBool = AtomicBool::new(false);

/// Returns `true` if the active MenuBar press cycle already closed an open popover on pointer-down.
#[inline]
pub fn is_menubar_toggle_consumed() -> bool {
    MENUBAR_CONSUMED_TOGGLE.load(Ordering::Acquire)
}

/// Explicitly clears the MenuBar toggle-consumed latch (called on pointer-up).
#[inline]
pub fn clear_menubar_toggle_consumed() {
    MENUBAR_CONSUMED_TOGGLE.store(false, Ordering::Release);
}

/// Latest Rune-measured logical DIP rects (`[x, y, width, height]`) for every MenuBar popover
/// trigger button, used to derive exact physical screen rects from `GetWindowRect(menubar_hwnd)`.
#[derive(Clone, Copy, Debug, Default)]
pub struct MenuBarTriggerLayoutRects {
    pub apple: [f32; 4],
    pub window: [f32; 4],
    pub workspace: [f32; 4],
    pub widgets: [f32; 4],
    pub settings: [f32; 4],
    pub network: [f32; 4],
    pub battery: [f32; 4],
    pub control_center: [f32; 4],
    pub clock: [f32; 4],
}

static MENUBAR_TRIGGER_RECTS: OnceLock<RwLock<MenuBarTriggerLayoutRects>> = OnceLock::new();
static MENUBAR_TRIGGER_RECTS_BY_MONITOR: OnceLock<RwLock<HashMap<isize, MenuBarTriggerLayoutRects>>> =
    OnceLock::new();
static PRIMARY_MENUBAR_MONITOR_ID: AtomicIsize = AtomicIsize::new(0);

fn trigger_rects_lock() -> &'static RwLock<MenuBarTriggerLayoutRects> {
    MENUBAR_TRIGGER_RECTS.get_or_init(|| RwLock::new(MenuBarTriggerLayoutRects::default()))
}

fn trigger_rects_by_monitor_lock() -> &'static RwLock<HashMap<isize, MenuBarTriggerLayoutRects>> {
    MENUBAR_TRIGGER_RECTS_BY_MONITOR.get_or_init(|| RwLock::new(HashMap::new()))
}

#[inline]
fn is_valid_rect(r: [f32; 4]) -> bool {
    r[2] > 0.5 && r[3] > 0.5 && r[0].is_finite() && r[1].is_finite()
}

fn merge_missing_rects(
    primary: MenuBarTriggerLayoutRects,
    fallback: MenuBarTriggerLayoutRects,
) -> MenuBarTriggerLayoutRects {
    #[inline]
    fn pick(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
        if is_valid_rect(a) { a } else { b }
    }
    MenuBarTriggerLayoutRects {
        apple: pick(primary.apple, fallback.apple),
        window: pick(primary.window, fallback.window),
        workspace: pick(primary.workspace, fallback.workspace),
        widgets: pick(primary.widgets, fallback.widgets),
        settings: pick(primary.settings, fallback.settings),
        network: pick(primary.network, fallback.network),
        battery: pick(primary.battery, fallback.battery),
        control_center: pick(primary.control_center, fallback.control_center),
        clock: pick(primary.clock, fallback.clock),
    }
}

/// Registers the active primary display's `HMONITOR`, migrating cached primary trigger rects
/// across Windows `HMONITOR` handle reassignments (e.g. monitor hot-plug/unplug) while keeping
/// slot `0` synchronized so static-position buttons (`AppleMenu`, etc.) remain clickable even
/// when Rune only re-layouts shifted siblings.
pub fn set_primary_menubar_monitor_id(new_monitor_id: isize) {
    if new_monitor_id == 0 {
        PRIMARY_MENUBAR_MONITOR_ID.store(0, Ordering::Release);
        return;
    }
    // Always acquire `by_monitor` BEFORE `slot0` to maintain a single strict lock order.
    let mut map = trigger_rects_by_monitor_lock()
        .write()
        .unwrap_or_else(|e| e.into_inner());
    let mut slot0 = trigger_rects_lock()
        .write()
        .unwrap_or_else(|e| e.into_inner());
    let prev = PRIMARY_MENUBAR_MONITOR_ID.swap(new_monitor_id, Ordering::AcqRel);
    let old_rects = if prev != 0 && prev != new_monitor_id {
        map.get(&prev).copied()
    } else {
        None
    };
    let cur_new = map.get(&new_monitor_id).copied().unwrap_or_default();
    let merged = merge_missing_rects(
        cur_new,
        merge_missing_rects(old_rects.unwrap_or_default(), *slot0),
    );
    map.insert(new_monitor_id, merged);
    *slot0 = merged;
}

pub(super) fn record_trigger_rect_for(
    monitor_id: isize,
    update: impl Fn(&mut MenuBarTriggerLayoutRects),
) {
    // Always acquire `by_monitor` BEFORE `slot0` to maintain a single strict lock order.
    if monitor_id == 0 {
        let mut guard = trigger_rects_lock()
            .write()
            .unwrap_or_else(|e| e.into_inner());
        update(&mut guard);
    } else {
        let mut map = trigger_rects_by_monitor_lock()
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let primary_id = PRIMARY_MENUBAR_MONITOR_ID.load(Ordering::Acquire);
        if monitor_id == primary_id {
            let mut slot0 = trigger_rects_lock()
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let entry = map.entry(monitor_id).or_default();
            update(entry);
            update(&mut slot0);
        } else {
            let entry = map.entry(monitor_id).or_default();
            update(entry);
        }
    }
}

pub(super) fn clear_battery_trigger_rect_for(monitor_id: isize) {
    let cur = read_trigger_rects_snapshot(monitor_id);
    if is_valid_rect(cur.battery) {
        record_trigger_rect_for(monitor_id, |r| r.battery = [0.0; 4]);
    }
}

/// Removes cached layout trigger rects when a secondary display is disconnected.
pub fn clear_menubar_trigger_rects_for_monitor(monitor_id: isize) {
    if monitor_id != 0 && monitor_id != PRIMARY_MENUBAR_MONITOR_ID.load(Ordering::Acquire) {
        let mut map = trigger_rects_by_monitor_lock()
            .write()
            .unwrap_or_else(|e| e.into_inner());
        map.remove(&monitor_id);
    }
}

#[inline]
fn read_trigger_rects_snapshot(monitor_id: isize) -> MenuBarTriggerLayoutRects {
    if monitor_id == 0 {
        return *trigger_rects_lock()
            .read()
            .unwrap_or_else(|e| e.into_inner());
    }
    let per_mon = trigger_rects_by_monitor_lock()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&monitor_id)
        .copied();
    let primary_id = PRIMARY_MENUBAR_MONITOR_ID.load(Ordering::Acquire);
    if primary_id == 0 || monitor_id == primary_id {
        let slot0 = *trigger_rects_lock()
            .read()
            .unwrap_or_else(|e| e.into_inner());
        match per_mon {
            Some(snap) => merge_missing_rects(snap, slot0),
            None => slot0,
        }
    } else {
        per_mon.unwrap_or_default()
    }
}

/// Returns the Rune-measured local DIP rect(s) (`[x, y, width, height]`) for the active MenuBar
/// trigger button(s) owning `kind` on `monitor_id` (falling back to default / center anchor).
pub fn menubar_trigger_rects_dip_for_monitor(
    monitor_id: isize,
    kind: MenuBarTriggerKind,
    anchor_x_dip: f32,
) -> Vec<[f32; 4]> {
    let snap = read_trigger_rects_snapshot(monitor_id);
    let mut out = Vec::with_capacity(3);
    match kind {
        MenuBarTriggerKind::AppleMenu => {
            if is_valid_rect(snap.apple) {
                out.push(snap.apple);
            }
        }
        MenuBarTriggerKind::WindowMenu => {
            if is_valid_rect(snap.window) {
                out.push(snap.window);
            }
        }
        MenuBarTriggerKind::WorkspaceMenu => {
            if is_valid_rect(snap.workspace) {
                out.push(snap.workspace);
            }
        }
        MenuBarTriggerKind::Widgets => {
            if is_valid_rect(snap.widgets) {
                out.push(snap.widgets);
            }
        }
        MenuBarTriggerKind::Settings => {
            if is_valid_rect(snap.settings) {
                out.push(snap.settings);
            }
        }
        MenuBarTriggerKind::Network => {
            if is_valid_rect(snap.network) {
                out.push(snap.network);
            }
        }
        MenuBarTriggerKind::Battery => {
            if is_valid_rect(snap.battery) {
                out.push(snap.battery);
            }
        }
        MenuBarTriggerKind::ControlCenter => {
            if is_valid_rect(snap.control_center) {
                out.push(snap.control_center);
            }
        }
        MenuBarTriggerKind::Clock => {
            if is_valid_rect(snap.clock) {
                out.push(snap.clock);
            }
        }
    }
    if out.is_empty() && anchor_x_dip.is_finite() {
        let fallback_w = match kind {
            MenuBarTriggerKind::AppleMenu => 28.0,
            MenuBarTriggerKind::WindowMenu
            | MenuBarTriggerKind::WorkspaceMenu
            | MenuBarTriggerKind::Widgets
            | MenuBarTriggerKind::Settings => 56.0,
            MenuBarTriggerKind::Network => 26.0,
            MenuBarTriggerKind::Battery => 64.0,
            MenuBarTriggerKind::ControlCenter => 36.0,
            MenuBarTriggerKind::Clock => 112.0,
        };
        out.push([
            (anchor_x_dip - fallback_w * 0.5).max(0.0),
            0.0,
            fallback_w,
            MENUBAR_HEIGHT_DIP,
        ]);
    }
    out
}

/// Returns the Rune-measured local DIP rect(s) (`[x, y, width, height]`) for the active MenuBar
/// trigger button(s) owning `kind`, falling back to a tight rect centered on `anchor_x_dip` if
/// layout has not yet reported that button.
pub fn menubar_trigger_rects_dip(kind: MenuBarTriggerKind, anchor_x_dip: f32) -> Vec<[f32; 4]> {
    menubar_trigger_rects_dip_for_monitor(0, kind, anchor_x_dip)
}

/// Returns `true` if `(x_dip, y_dip)` in MenuBar-window DIPs falls inside the measured Clock button rect.
pub fn is_clock_hit_dip(x_dip: f32, y_dip: f32) -> bool {
    let snap = read_trigger_rects_snapshot(0);
    let r = snap.clock;
    is_valid_rect(r)
        && x_dip >= r[0]
        && x_dip <= r[0] + r[2]
        && y_dip >= r[1]
        && y_dip <= r[1] + r[3]
}

/// Hit-tests `(x_dip, y_dip)` in MenuBar-window DIPs for a specific `monitor_id`.
pub fn hit_test_menubar_trigger_dip_for_monitor(
    monitor_id: isize,
    x_dip: f32,
    y_dip: f32,
) -> Option<MenuBarPopoverTrigger> {
    if !x_dip.is_finite()
        || !y_dip.is_finite()
        || !(0.0..=MENUBAR_HEIGHT_DIP).contains(&y_dip)
    {
        return None;
    }
    let snap = read_trigger_rects_snapshot(monitor_id);
    let rect_contains = |r: [f32; 4]| -> bool {
        is_valid_rect(r)
            && x_dip >= r[0]
            && x_dip <= r[0] + r[2]
            && y_dip >= r[1]
            && y_dip <= r[1] + r[3]
    };
    let anchor = |r: [f32; 4]| r[0] + r[2] * 0.5;

    if rect_contains(snap.apple) {
        Some(MenuBarPopoverTrigger::AppleMenu {
            anchor_x_dip: anchor(snap.apple),
        })
    } else if rect_contains(snap.window) {
        Some(MenuBarPopoverTrigger::WindowMenu {
            anchor_x_dip: anchor(snap.window),
        })
    } else if rect_contains(snap.workspace) {
        Some(MenuBarPopoverTrigger::WorkspaceMenu {
            anchor_x_dip: anchor(snap.workspace),
        })
    } else if rect_contains(snap.widgets) {
        Some(MenuBarPopoverTrigger::Widgets {
            anchor_x_dip: anchor(snap.widgets),
        })
    } else if rect_contains(snap.settings) {
        Some(MenuBarPopoverTrigger::Settings {
            anchor_x_dip: anchor(snap.settings),
        })
    } else if rect_contains(snap.network) {
        Some(MenuBarPopoverTrigger::Network {
            anchor_x_dip: anchor(snap.network),
        })
    } else if rect_contains(snap.battery) {
        Some(MenuBarPopoverTrigger::Battery {
            anchor_x_dip: anchor(snap.battery),
        })
    } else if rect_contains(snap.control_center) {
        Some(MenuBarPopoverTrigger::ControlCenter {
            anchor_x_dip: anchor(snap.control_center),
        })
    } else if rect_contains(snap.clock) {
        Some(MenuBarPopoverTrigger::Clock {
            anchor_x_dip: anchor(snap.clock),
        })
    } else {
        None
    }
}

/// Hit-tests `(x_dip, y_dip)` in default MenuBar-window DIPs (`monitor_id == 0`).
pub fn hit_test_menubar_trigger_dip(x_dip: f32, y_dip: f32) -> Option<MenuBarPopoverTrigger> {
    hit_test_menubar_trigger_dip_for_monitor(0, x_dip, y_dip)
}

/// Identity pass-through preserved for MenuBar popover trigger buttons.
///
/// MenuBar popover clicks and hover-to-switch transitions are 100% driven by `shell-app`'s Win32
/// `MenuSessionFsm` via [`hit_test_menubar_trigger_dip`], so Rune MUST NOT bind `.press_on_down()`,
/// `.on_press_tx(...)`, `.on_hover_change(...)`, or `.on_drag(...)` popover handlers here.
#[inline]
pub(super) fn bind_menubar_popover_trigger(el: El) -> El {
    el
}

/// Attaches direct Rune `.on_press` popover dispatch when `enabled` (`--desktop` headless runs
/// where Win32 `MenuBarCompositor` subclasses do not exist), leaving live mode single-channel.
pub(super) fn bind_headless_menubar_trigger(
    el: El,
    enabled: bool,
    kind: MenuBarTriggerKind,
) -> El {
    if !enabled {
        return el;
    }
    el.on_press(move |state: &mut MenuBarState| {
        let trigger = match kind {
            MenuBarTriggerKind::AppleMenu => MenuBarPopoverTrigger::AppleMenu {
                anchor_x_dip: state.anchors.apple_x,
            },
            MenuBarTriggerKind::WindowMenu => MenuBarPopoverTrigger::WindowMenu {
                anchor_x_dip: state.anchors.window_x,
            },
            MenuBarTriggerKind::WorkspaceMenu => MenuBarPopoverTrigger::WorkspaceMenu {
                anchor_x_dip: state.anchors.workspace_x,
            },
            MenuBarTriggerKind::Widgets => MenuBarPopoverTrigger::Widgets {
                anchor_x_dip: state.anchors.widgets_x,
            },
            MenuBarTriggerKind::Settings => MenuBarPopoverTrigger::Settings {
                anchor_x_dip: state.anchors.settings_x,
            },
            MenuBarTriggerKind::Network => MenuBarPopoverTrigger::Network {
                anchor_x_dip: state.anchors.network_x,
            },
            MenuBarTriggerKind::Battery => MenuBarPopoverTrigger::Battery {
                anchor_x_dip: state.anchors.battery_x,
            },
            MenuBarTriggerKind::ControlCenter => MenuBarPopoverTrigger::ControlCenter {
                anchor_x_dip: state.anchors.control_center_x,
            },
            MenuBarTriggerKind::Clock => MenuBarPopoverTrigger::Clock {
                anchor_x_dip: state.anchors.clock_x,
            },
        };
        if let Some(ref cb) = state.callbacks.on_popover_trigger {
            cb(trigger);
        }
    })
}

#[cfg(test)]
pub(crate) static TRIGGER_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_monitor_handle_reassignment_preserves_static_apple_trigger_rect_and_isolates_secondary() {
        let _guard = TRIGGER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let old_primary = 0x1005c_isize;
        let new_primary = 0x1cc10b13_isize;
        let secondary = 0x20001_isize;

        set_primary_menubar_monitor_id(0);
        clear_menubar_trigger_rects_for_monitor(old_primary);
        clear_menubar_trigger_rects_for_monitor(new_primary);
        clear_menubar_trigger_rects_for_monitor(secondary);
        {
            *trigger_rects_lock().write().unwrap() = MenuBarTriggerLayoutRects::default();
        }

        set_primary_menubar_monitor_id(old_primary);
        record_trigger_rect_for(old_primary, |r| r.apple = [6.0, 2.0, 28.0, 24.0]);
        record_trigger_rect_for(old_primary, |r| r.window = [120.0, 2.0, 48.0, 24.0]);
        assert!(matches!(
            hit_test_menubar_trigger_dip_for_monitor(old_primary, 18.0, 14.0),
            Some(MenuBarPopoverTrigger::AppleMenu { .. })
        ));

        // Simulate hot-plug rotating primary HMONITOR and only shifted WindowMenu re-firing layout.
        record_trigger_rect_for(new_primary, |r| r.window = [148.0, 2.0, 48.0, 24.0]);
        set_primary_menubar_monitor_id(new_primary);

        assert!(matches!(
            hit_test_menubar_trigger_dip_for_monitor(new_primary, 18.0, 14.0),
            Some(MenuBarPopoverTrigger::AppleMenu { .. })
        ));
        let apple_rects = menubar_trigger_rects_dip_for_monitor(
            new_primary,
            MenuBarTriggerKind::AppleMenu,
            f32::NAN,
        );
        assert_eq!(apple_rects, vec![[6.0, 2.0, 28.0, 24.0]]);

        let win_rects = menubar_trigger_rects_dip_for_monitor(
            new_primary,
            MenuBarTriggerKind::WindowMenu,
            f32::NAN,
        );
        assert_eq!(win_rects, vec![[148.0, 2.0, 48.0, 24.0]]);

        // Secondary display must never inherit primary slot-0 rects when its own rects are empty.
        assert!(hit_test_menubar_trigger_dip_for_monitor(secondary, 18.0, 14.0).is_none());
        record_trigger_rect_for(secondary, |r| r.apple = [10.0, 2.0, 28.0, 24.0]);
        assert!(matches!(
            hit_test_menubar_trigger_dip_for_monitor(secondary, 22.0, 14.0),
            Some(MenuBarPopoverTrigger::AppleMenu { .. })
        ));

        // Cleanup shared globals so sibling unit tests stay isolated.
        set_primary_menubar_monitor_id(0);
        clear_menubar_trigger_rects_for_monitor(old_primary);
        clear_menubar_trigger_rects_for_monitor(new_primary);
        clear_menubar_trigger_rects_for_monitor(secondary);
        *trigger_rects_lock().write().unwrap() = MenuBarTriggerLayoutRects::default();
    }
}
