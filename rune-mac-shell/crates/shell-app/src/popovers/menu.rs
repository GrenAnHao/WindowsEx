//! MenuBar dropdown menus, Dock context menus, Downloads Stack popover, hover-switch
//! coordination, and tray/network tooltip bubbles.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use shell_compositor::{PopoverAnchor, is_alt_key_down};
use shell_ui::{
    DownloadsStackItem, MENUBAR_HEIGHT_DIP, MENUBAR_TRAY_ITEM_W_DIP, MenuBarPopoverTrigger,
    MenuBarTriggerKind, NETWORK_POPOVER_WIDTH_DIP, PopoverContent, PopoverMenuItem, UiLocale,
    build_apple_menu_items_with_search_hotkey, build_apps_launcher_dock_menu,
    build_dock_settings_menu_full, build_downloads_stack_menu, build_trash_menu,
    build_window_menu_items, build_workspace_menu_items, is_virtual_apps_launcher_id,
    menubar::{menubar_trigger_rects_dip, menubar_trigger_rects_dip_for_monitor},
};
use shell_win32::{
    DEFAULT_FOLDER_STACK_LIMIT, MenuSessionEvent, MenuSessionState, MenuSessionTrigger,
    cancel_previous_tray_menu_owner, get_cursor_pos_px, hidden_app_hwnds, is_hwnd_app_hidden,
    is_window_topmost, list_recent_folder_items, log_info, resolve_downloads_folder,
};

use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::control_center::{
    build_control_center_state, build_network_menu_state, kickoff_control_center_async_probes,
    kickoff_network_menu_async_refresh,
};
use super::controller::{
    ActivePopoverSource, MENUBAR_NETWORK_TOOLTIP_ID, PopoverController, PopoverMonitorContext,
};
use super::notification_center::{
    build_notification_center_state, kickoff_notification_center_async_refresh,
};

fn language_switch_menu_label(locale: UiLocale) -> &'static str {
    match locale {
        UiLocale::ZhCn => "切换为 English",
        UiLocale::EnUs => "Switch to 中文",
    }
}

pub(super) fn build_apple_popover_content(
    locale: UiLocale,
    search_hotkey: &str,
    runtime: &ShellRuntime,
) -> PopoverContent {
    let auto_hide = runtime.dock_auto_hide_enabled.load(Ordering::Acquire);
    let mut items = build_apple_menu_items_with_search_hotkey(locale, auto_hide, search_hotkey);
    // Insert one-click language switch right alongside shell preferences.
    let insert_pos = items
        .iter()
        .position(|it| matches!(it, PopoverMenuItem::Action { id, .. } if id == "apple:autohide"))
        .map(|idx| idx + 1)
        .unwrap_or(items.len());
    items.insert(
        insert_pos,
        PopoverMenuItem::action("apple:toggle_lang", language_switch_menu_label(locale)),
    );
    PopoverContent::Menu { title: None, items }
}

pub(super) fn build_window_popover_content(locale: UiLocale, runtime: &ShellRuntime) -> PopoverContent {
    let target_hwnd = runtime.active_foreground_target_hwnd();
    let has_target = target_hwnd.is_some();
    let topmost = target_hwnd.is_some_and(is_window_topmost);
    let items = build_window_menu_items(locale, has_target, topmost);
    PopoverContent::Menu { title: None, items }
}

pub(super) fn build_workspace_popover_content(
    locale: UiLocale,
    hotkey_label: &str,
    runtime: &ShellRuntime,
) -> PopoverContent {
    let auto_hide = runtime.dock_auto_hide_enabled.load(Ordering::Acquire);
    let desktop_vis = runtime.desktop_icons_visible.load(Ordering::Acquire);
    let mut items = build_workspace_menu_items(locale, hotkey_label, auto_hide, desktop_vis);
    let insert_pos = items
        .iter()
        .position(|it| matches!(it, PopoverMenuItem::Action { id, .. } if id == "ws:desktop_icons"))
        .map(|idx| idx + 1)
        .unwrap_or(items.len());
    items.insert(
        insert_pos,
        PopoverMenuItem::action("ws:toggle_lang", language_switch_menu_label(locale)),
    );
    PopoverContent::Menu { title: None, items }
}

pub fn build_dock_app_menu_content(
    app_id: &str,
    locale: UiLocale,
    runtime: &ShellRuntime,
) -> Option<PopoverContent> {
    let entry = runtime.find_dock_entry_by_app_id(app_id)?;

    let is_pinned = runtime
        .pin_store
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_pinned(&entry.app_id)
        || entry.is_pinned;

    let s = locale.strings();
    let open_windows_header = match locale {
        UiLocale::ZhCn => "打开窗口",
        UiLocale::EnUs => s.menu_open_windows_header,
    };

    let is_background_tray_resident = runtime.is_entry_background_tray_resident(&entry);
    let mut items = Vec::new();
    if is_background_tray_resident && entry.windows.is_empty() {
        items.push(PopoverMenuItem::action(
            format!("dock:show_main:{}", entry.app_id),
            s.menu_show_main_window,
        ));
    }
    if !entry.windows.is_empty() {
        items.push(PopoverMenuItem::Header(open_windows_header.into()));
        for w in entry.windows.iter().take(8) {
            let label = truncate_menu_label(&w.title, 34, locale);
            items.push(
                PopoverMenuItem::action(format!("dock:focus:{}", w.hwnd), label)
                    .checked(w.is_active),
            );
        }
        items.push(PopoverMenuItem::Separator);
    }

    if entry.launch_path.is_some() || entry.exe_path.is_some() {
        items.push(PopoverMenuItem::action(
            format!("dock:new_window:{}", entry.app_id),
            s.menu_new_window,
        ));
    }

    if is_pinned {
        items.push(PopoverMenuItem::action(
            format!("dock:unpin:{}", entry.app_id),
            s.menu_remove_from_dock,
        ));
    } else {
        if entry.launch_path.is_some() || entry.exe_path.is_some() {
            items.push(PopoverMenuItem::action(
                format!("dock:pin:{}", entry.app_id),
                s.menu_keep_in_dock,
            ));
        }
        if !entry.is_running && runtime.is_recent_non_running_app(&entry.app_id) {
            items.push(PopoverMenuItem::action(
                format!("dock:remove_recent:{}", entry.app_id),
                s.menu_remove_from_recents,
            ));
        }
    }

    if entry.exe_path.is_some() || entry.launch_path.is_some() {
        items.push(PopoverMenuItem::action(
            format!("dock:reveal:{}", entry.app_id),
            s.menu_show_in_explorer,
        ));
    }

    items.push(PopoverMenuItem::Separator);
    items.push(PopoverMenuItem::action(
        format!("dock:change_icon:{}", entry.app_id),
        s.menu_change_icon,
    ));
    if runtime.has_custom_icon_override(&entry.app_id) {
        items.push(PopoverMenuItem::action(
            format!("dock:reset_icon:{}", entry.app_id),
            s.menu_reset_icon,
        ));
    }

    let hidden_hwnds = hidden_app_hwnds(&entry.app_id);
    let has_hidden = !hidden_hwnds.is_empty();
    let has_visible_unminimized = entry
        .windows
        .iter()
        .any(|w| !w.is_minimized && !is_hwnd_app_hidden(w.hwnd));
    let has_running_windows =
        entry.is_running && (!entry.hwnds.is_empty() || !entry.windows.is_empty() || has_hidden);
    items.push(PopoverMenuItem::Separator);
    if entry.is_running && has_hidden && !has_visible_unminimized {
        items.push(
            PopoverMenuItem::action(format!("dock:unhide:{}", entry.app_id), s.menu_show)
                .enabled(true)
                .alt(format!("dock:hide_others:{}", entry.app_id), s.menu_hide_others),
        );
    } else {
        items.push(
            PopoverMenuItem::action(format!("dock:hide:{}", entry.app_id), s.menu_hide)
                .enabled(entry.is_running && (has_visible_unminimized || !entry.hwnds.is_empty()))
                .alt(format!("dock:hide_others:{}", entry.app_id), s.menu_hide_others),
        );
    }
    items.push(
        PopoverMenuItem::action(
            format!("dock:close_all:{}", entry.app_id),
            s.menu_close_all_windows,
        )
        .enabled(has_running_windows),
    );
    items.push(
        PopoverMenuItem::action(format!("dock:quit:{}", entry.app_id), s.menu_quit)
            .enabled(entry.is_running || is_background_tray_resident)
            .alt(format!("dock:force_quit:{}", entry.app_id), s.menu_force_quit)
            .alt_destructive(true),
    );

    Some(PopoverContent::Menu {
        title: Some(truncate_menu_label(&entry.title, 30, locale)),
        items,
    })
}

fn format_relative_time_label(timestamp_unix_secs: u64, now_unix_secs: u64, locale: UiLocale) -> String {
    if timestamp_unix_secs == 0 {
        return String::new();
    }
    let delta = now_unix_secs.saturating_sub(timestamp_unix_secs);
    match locale {
        UiLocale::ZhCn => {
            if delta < 60 {
                "刚刚".to_string()
            } else if delta < 3600 {
                format!("{} 分钟前", delta / 60)
            } else if delta < 86_400 {
                format!("{} 小时前", delta / 3600)
            } else if delta < 86_400 * 30 {
                format!("{} 天前", delta / 86_400)
            } else {
                format!("{} 个月前", (delta / (86_400 * 30)).max(1))
            }
        }
        UiLocale::EnUs => {
            if delta < 60 {
                "Just now".to_string()
            } else if delta < 3600 {
                format!("{}m ago", delta / 60)
            } else if delta < 86_400 {
                format!("{}h ago", delta / 3600)
            } else if delta < 86_400 * 30 {
                format!("{}d ago", delta / 86_400)
            } else {
                format!("{}mo ago", (delta / (86_400 * 30)).max(1))
            }
        }
    }
}

/// Enumerates up to 15 newest visible files/folders inside the configured Downloads Stack folder
/// and builds a [`PopoverContent::DownloadsStack`] payload (safe to call off the UI thread).
pub fn build_downloads_stack_content(
    folder_override: Option<&str>,
    locale: UiLocale,
) -> PopoverContent {
    let s = locale.strings();
    let is_zh = locale == UiLocale::ZhCn;
    let folder_opt = resolve_downloads_folder(folder_override);
    let Some(dir) = folder_opt else {
        return PopoverContent::DownloadsStack {
            folder_title: s.dock_downloads_label.to_string(),
            folder_path: String::new(),
            items: Vec::new(),
            error_or_empty_hint: Some(s.downloads_unreachable.to_string()),
            is_zh,
        };
    };

    let folder_path = dir.to_string_lossy().into_owned();
    let folder_title = if folder_override.is_some_and(|raw| !raw.trim().is_empty()) {
        dir.file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| s.dock_downloads_label.to_string())
    } else {
        s.dock_downloads_label.to_string()
    };

    if !dir.exists() || !dir.is_dir() {
        return PopoverContent::DownloadsStack {
            folder_title,
            folder_path,
            items: Vec::new(),
            error_or_empty_hint: Some(s.downloads_unreachable.to_string()),
            is_zh,
        };
    }

    let now_unix_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let entries = list_recent_folder_items(&dir, DEFAULT_FOLDER_STACK_LIMIT);
    let items: Vec<DownloadsStackItem> = entries
        .into_iter()
        .map(|entry| {
            let rel = format_relative_time_label(entry.timestamp_unix_secs, now_unix_secs, locale);
            DownloadsStackItem::new(
                entry.name,
                entry.path.to_string_lossy().into_owned(),
                entry.is_dir,
                rel,
            )
        })
        .collect();
    let error_or_empty_hint = items.is_empty().then(|| s.downloads_empty.to_string());

    PopoverContent::DownloadsStack {
        folder_title,
        folder_path,
        items,
        error_or_empty_hint,
        is_zh,
    }
}

pub(super) fn build_downloads_stack_menu_content(locale: UiLocale) -> PopoverContent {
    let (title, items) = build_downloads_stack_menu(locale);
    PopoverContent::Menu {
        title: Some(title),
        items,
    }
}

pub(super) fn build_apps_launcher_menu_content(locale: UiLocale) -> PopoverContent {
    let (title, items) = build_apps_launcher_dock_menu(locale);
    PopoverContent::Menu {
        title: Some(title),
        items,
    }
}


pub(super) fn build_dock_settings_menu_content(locale: UiLocale, runtime: &ShellRuntime) -> PopoverContent {
    let items = build_dock_settings_menu_full(
        locale,
        runtime.dock_auto_hide_enabled.load(Ordering::Acquire),
        runtime.show_recents_enabled(),
        runtime.downloads_stack_enabled(),
        runtime.show_apps_launcher_enabled(),
        runtime.separate_spaces_enabled(),
        runtime.icon_tiles_enabled(),
        runtime.dock_icon_size_dip(),
        runtime.dock_magnify_percent(),
    );
    PopoverContent::Menu { title: None, items }
}

pub(super) fn build_recycle_bin_menu_content(locale: UiLocale, runtime: &ShellRuntime) -> PopoverContent {
    let status = *runtime
        .last_recycle_status
        .read()
        .unwrap_or_else(|e| e.into_inner());
    let (title, items) = build_trash_menu(locale, status.is_empty, status.item_count);
    PopoverContent::Menu {
        title: Some(title),
        items,
    }
}


fn build_menubar_trigger_payload(
    trigger: MenuBarPopoverTrigger,
    runtime: &ShellRuntime,
    hotkey_label: &str,
) -> (PopoverAnchor, PopoverContent) {
    let locale = runtime.locale();
    match trigger {
        MenuBarPopoverTrigger::AppleMenu { anchor_x_dip } => (
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: (anchor_x_dip - 12.0).max(6.0),
                menubar_height_dip: MENUBAR_HEIGHT_DIP,
            },
            build_apple_popover_content(locale, hotkey_label, runtime),
        ),
        MenuBarPopoverTrigger::WindowMenu { anchor_x_dip } => (
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: (anchor_x_dip - 20.0).max(6.0),
                menubar_height_dip: MENUBAR_HEIGHT_DIP,
            },
            build_window_popover_content(locale, runtime),
        ),
        MenuBarPopoverTrigger::WorkspaceMenu { anchor_x_dip } => (
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: (anchor_x_dip - 24.0).max(6.0),
                menubar_height_dip: MENUBAR_HEIGHT_DIP,
            },
            build_workspace_popover_content(locale, hotkey_label, runtime),
        ),
        MenuBarPopoverTrigger::ControlCenter { .. } => {
            // NEVER block the STA UI thread on WinRT `IAsyncOperation`; build immediately from the
            // cached snapshot and wake the background MTA status worker to refresh asynchronously.
            runtime.request_media_refresh();
            let cc = build_control_center_state(runtime);
            (
                PopoverAnchor::TopRight {
                    margin_right_dip: 8.0,
                    menubar_height_dip: MENUBAR_HEIGHT_DIP,
                },
                PopoverContent::ControlCenter(cc),
            )
        }
        MenuBarPopoverTrigger::Network { anchor_x_dip } => {
            let net_menu = build_network_menu_state(runtime);
            (
                PopoverAnchor::BelowMenuBar {
                    anchor_x_dip: (anchor_x_dip - NETWORK_POPOVER_WIDTH_DIP * 0.5).max(8.0),
                    menubar_height_dip: MENUBAR_HEIGHT_DIP,
                },
                PopoverContent::NetworkMenu(net_menu),
            )
        }
        MenuBarPopoverTrigger::Clock { .. } => {
            // Plain Clock click opens Notification Center (Alt+Click toggles DND before reaching here).
            let nc = build_notification_center_state(runtime);
            (
                PopoverAnchor::TopRight {
                    margin_right_dip: 8.0,
                    menubar_height_dip: MENUBAR_HEIGHT_DIP,
                },
                PopoverContent::NotificationCenter(nc),
            )
        }
    }
}

/// Opens or toggles the MenuBar popover corresponding to `trigger` on the primary display.
#[allow(dead_code)]
pub fn handle_menubar_trigger(
    trigger: MenuBarPopoverTrigger,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    handle_menubar_trigger_on_monitor(trigger, None, runtime, popovers, spotlight);
}

/// Global `Win+X` quick-link hotkey handler: toggles the top-left MenuBar menu cleanly on the
/// active cursor/focus monitor and settles the session in `StickyOpen` without activating a HWND.
pub fn toggle_apple_menu_from_hotkey(
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    if let Ok(mut ctrl) = popovers.lock()
        && ctrl.active_menubar_trigger() == Some(MenuBarTriggerKind::AppleMenu)
    {
        ctrl.close(runtime);
        return;
    }

    let topology = runtime.current_monitor_topology();
    let cursor_desc =
        get_cursor_pos_px().and_then(|(cx, cy)| topology.monitor_at_point(cx, cy).copied());
    let focus_hmon = runtime.active_focus_monitor();
    let target_desc = cursor_desc
        .or_else(|| topology.find_by_hmonitor(focus_hmon).copied())
        .or_else(|| topology.primary().copied());
    let monitor_ctx = target_desc
        .map(|desc| {
            let layout = crate::layout::compute_shell_layout_from_metrics(desc.metrics);
            let mb_hwnd = runtime.menubar_hwnd_for_monitor(desc.hmonitor);
            PopoverMonitorContext::for_menubar(desc.hmonitor, desc.metrics, layout, mb_hwnd)
        })
        .unwrap_or_else(|| PopoverMonitorContext::primary(runtime));

    let per_mon = menubar_trigger_rects_dip_for_monitor(
        monitor_ctx.monitor_id,
        MenuBarTriggerKind::AppleMenu,
        f32::NAN,
    );
    let rects = if per_mon.is_empty() {
        menubar_trigger_rects_dip(MenuBarTriggerKind::AppleMenu, f32::NAN)
    } else {
        per_mon
    };
    let anchor_x_dip = rects
        .first()
        .map(|r| r[0] + r[2] * 0.5)
        .filter(|x| x.is_finite() && *x > 0.0)
        .unwrap_or(20.0);

    cancel_previous_tray_menu_owner();
    runtime.set_active_focus_monitor(monitor_ctx.monitor_id);
    if runtime.menu_session_state() != MenuSessionState::Idle {
        runtime.force_close_menu_session();
    }
    let _ = runtime.handle_menu_session(MenuSessionEvent::PressMenuBarTrigger {
        trigger: MenuSessionTrigger::Apple,
    });
    handle_menubar_trigger_on_monitor(
        MenuBarPopoverTrigger::AppleMenu { anchor_x_dip },
        Some(monitor_ctx),
        runtime,
        popovers,
        spotlight,
    );
    let _ = runtime.handle_menu_session(MenuSessionEvent::ReleasePointer {
        on_menubar_trigger: Some(MenuSessionTrigger::Apple),
        in_menubar: true,
        popover_hit: None,
    });
    if let Ok(ctrl) = popovers.lock() {
        ctrl.sync_dismiss_guard_paused(runtime);
    }
}


/// Monitor-aware variant of [`handle_menubar_trigger`] anchoring MenuBar popovers on a specific display.
pub fn handle_menubar_trigger_on_monitor(
    trigger: MenuBarPopoverTrigger,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    let _stage = enter_ui_stage(UiStage::MenuBarTrigger);
    let kind = trigger.kind();
    if matches!(trigger, MenuBarPopoverTrigger::Clock { .. })
        && (runtime.is_option_alt_held() || is_alt_key_down())
    {
        let _ = runtime.toggle_do_not_disturb();
        if runtime.is_notification_center_open()
            && let Ok(mut ctrl) = popovers.lock()
        {
            ctrl.refresh_open_notification_center_in_place(runtime, popovers);
        }
        return;
    }
    // Ensure Spotlight closes (lock-free) if a MenuBar menu is opened.
    let spotlight_open = spotlight.lock().is_ok_and(|sp| sp.is_open());
    if spotlight_open {
        SpotlightController::close_arc(spotlight, runtime);
    }

    let cc_target_hmon = if kind == MenuBarTriggerKind::ControlCenter {
        let hmon = monitor_ctx
            .map(|c| c.monitor_id)
            .filter(|&id| id != 0)
            .unwrap_or_else(|| runtime.primary_monitor_id());
        runtime.set_control_center_active_hmonitor(hmon);
        runtime.set_sound_outputs_expanded(false);
        Some(hmon)
    } else {
        None
    };

    if kind == MenuBarTriggerKind::Clock && !runtime.is_notification_center_open() {
        runtime.clear_notification_expanded_groups();
    }

    log_info(format!("menubar trigger kind={kind:?} trigger={trigger:?}"));
    let hotkey_label = popovers
        .lock()
        .map(|p| p.launcher_hotkey_label().to_string())
        .unwrap_or_else(|_| "Alt+Space".to_string());
    let (anchor, content) = build_menubar_trigger_payload(trigger, runtime, &hotkey_label);

    let active_after = if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            ActivePopoverSource::MenuBar(kind),
            anchor,
            monitor_ctx,
            content,
            runtime,
            popovers,
        );
        ctrl.active_menubar_trigger()
    } else {
        None
    };
    if active_after == Some(MenuBarTriggerKind::ControlCenter)
        && let Some(hmon) = cc_target_hmon
    {
        kickoff_control_center_async_probes(hmon, runtime, popovers);
    } else if active_after == Some(MenuBarTriggerKind::Network) {
        kickoff_network_menu_async_refresh(runtime);
    } else if active_after == Some(MenuBarTriggerKind::Clock) {
        kickoff_notification_center_async_refresh(runtime, popovers);
    }
}

/// Switches an already-open MenuBar popover to `trigger` (`SwitchMenu` from press-drag-release or
/// Hover-to-Switch) without closing on matching triggers.
#[allow(dead_code)]
pub fn switch_menubar_menu_in_place(
    trigger: MenuBarPopoverTrigger,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    handle_menubar_hover_switch_on_monitor(trigger, None, runtime, popovers);
}

/// Monitor-aware variant of [`switch_menubar_menu_in_place`].
pub fn switch_menubar_menu_in_place_on_monitor(
    trigger: MenuBarPopoverTrigger,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    handle_menubar_hover_switch_on_monitor(trigger, monitor_ctx, runtime, popovers);
}

/// macOS MenuBar Hover-to-Switch: while ANY MenuBar menu or Control Center is already open,
/// horizontally hovering another MenuBar trigger seamlessly switches & repositions `PopoverWindow`
/// in-place without requiring a click.
#[allow(dead_code)]
pub fn handle_menubar_hover_switch(
    trigger: MenuBarPopoverTrigger,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    handle_menubar_hover_switch_on_monitor(trigger, None, runtime, popovers);
}

/// Monitor-aware variant of [`handle_menubar_hover_switch`].
pub fn handle_menubar_hover_switch_on_monitor(
    trigger: MenuBarPopoverTrigger,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let _stage = enter_ui_stage(UiStage::MenuBarHoverSwitch);
    let target_kind = trigger.kind();
    let hotkey_label = {
        let Ok(ctrl) = popovers.lock() else {
            return;
        };
        let Some(active_kind) = ctrl.active_menubar_trigger() else {
            return;
        };
        if active_kind == target_kind {
            return;
        }
        ctrl.launcher_hotkey_label().to_string()
    };

    let cc_target_hmon = if target_kind == MenuBarTriggerKind::ControlCenter {
        let hmon = monitor_ctx
            .map(|c| c.monitor_id)
            .filter(|&id| id != 0)
            .unwrap_or_else(|| runtime.primary_monitor_id());
        runtime.set_control_center_active_hmonitor(hmon);
        runtime.set_sound_outputs_expanded(false);
        Some(hmon)
    } else {
        None
    };

    let (anchor, content) = build_menubar_trigger_payload(trigger, runtime, &hotkey_label);
    let switched_kind = if let Ok(mut ctrl) = popovers.lock()
        && ctrl.active_menubar_trigger().is_some()
        && ctrl.active_menubar_trigger() != Some(target_kind)
    {
        ctrl.last_hover_switch_at = Some(Instant::now());
        ctrl.show_content_on_monitor(
            ActivePopoverSource::MenuBar(target_kind),
            anchor,
            monitor_ctx,
            content,
            false,
            true,
            runtime,
            popovers,
        );
        Some(target_kind)
    } else {
        None
    };
    if switched_kind == Some(MenuBarTriggerKind::ControlCenter)
        && let Some(hmon) = cc_target_hmon
    {
        kickoff_control_center_async_probes(hmon, runtime, popovers);
    } else if switched_kind == Some(MenuBarTriggerKind::Network) {
        kickoff_network_menu_async_refresh(runtime);
    } else if switched_kind == Some(MenuBarTriggerKind::Clock) {
        runtime.clear_notification_expanded_groups();
        kickoff_notification_center_async_refresh(runtime, popovers);
    }
}

/// Returns `true` if `cursor_px` lies within the MenuBar tray icon hit-box centered at
/// `anchor_x_dip` (plus `1.0 DIP` tolerance).
pub(crate) fn cursor_within_tray_icon(
    cursor_px: (i32, i32),
    menubar_pos_px: (i32, i32),
    scale: f32,
    anchor_x_dip: f32,
) -> bool {
    let eff_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let local_x = (cursor_px.0 - menubar_pos_px.0) as f32 / eff_scale;
    let local_y = (cursor_px.1 - menubar_pos_px.1) as f32 / eff_scale;
    (local_x - anchor_x_dip).abs() <= MENUBAR_TRAY_ITEM_W_DIP * 0.5 + 1.0
        && (0.0..=MENUBAR_HEIGHT_DIP).contains(&local_y)
}

/// Shows a lightweight floating tooltip bubble below a MenuBar system tray icon when no menu
/// or Control Center popover is currently open.
#[allow(dead_code)]
pub fn show_tray_tooltip_bubble(
    tray_id: &str,
    tooltip: &str,
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    show_tray_tooltip_bubble_on_monitor(tray_id, tooltip, anchor_x_dip, None, runtime, popovers);
}

/// Monitor-aware variant of [`show_tray_tooltip_bubble`].
#[allow(dead_code)]
pub fn show_tray_tooltip_bubble_on_monitor(
    tray_id: &str,
    tooltip: &str,
    anchor_x_dip: f32,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.show_tray_tooltip_on_monitor(
            tray_id.to_string(),
            tooltip.to_string(),
            anchor_x_dip,
            monitor_ctx,
            runtime,
            popovers,
        );
    }
}

/// Dismisses any visible tray tooltip bubble without disturbing open menus or Control Center.
pub fn hide_tray_tooltip_bubble(
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.close_tooltip_only(runtime);
    }
}

/// Immediately hard-hides any visible tray tooltip bubble in `0 ms` (`hide_overlay_window` +
/// `PopoverState::hard_hide`) without disturbing open menus, Control Center, or Spotlight.
pub fn hard_hide_tray_tooltip_bubble(
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.close_tooltip_hard(runtime);
    }
}

/// Shows the MenuBar external network icon's frosted hover focus-tooltip bubble directly below
/// `menubar-network` when no MenuBar popover or menu is currently open.
pub fn show_menubar_network_hover_tooltip_on_monitor(
    tooltip: &str,
    anchor_x_dip: f32,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if runtime.is_menubar_popover_open() {
        return;
    }
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.show_tray_tooltip_on_monitor(
            MENUBAR_NETWORK_TOOLTIP_ID.to_string(),
            tooltip.to_string(),
            anchor_x_dip,
            monitor_ctx,
            runtime,
            popovers,
        );
    }
}

/// Hard-hides the MenuBar external network icon's hover focus-tooltip without disturbing open
/// Network Switcher popovers, Control Center, menus, or third-party tray tooltips.
pub fn hide_menubar_network_hover_tooltip(
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.close_network_tooltip_hard(runtime);
    }
}


/// Opens a localized right-click context menu above a Dock application icon on the active Dock.
/// `anchor_x_dip` is Dock-window-local and translated to monitor-relative DIPs via `dock_offset_x_dip`.
pub fn open_dock_app_context_menu(
    app_id: &str,
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let ctx = PopoverMonitorContext::active_dock(runtime);
    open_dock_app_context_menu_on_monitor(app_id, anchor_x_dip, ctx, runtime, popovers);
}

/// Monitor-aware variant of [`open_dock_app_context_menu`] supporting both the primary Dock and
/// multi-monitor secondary Docks (and routing virtual `rune:apps` to its compact 2-item menu).
pub fn open_dock_app_context_menu_on_monitor(
    app_id: &str,
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    let locale = runtime.locale();
    let (source, content) = if is_virtual_apps_launcher_id(app_id) {
        (
            ActivePopoverSource::DockAppsLauncherMenu,
            build_apps_launcher_menu_content(locale),
        )
    } else {
        let Some(content) = build_dock_app_menu_content(app_id, locale, runtime) else {
            return;
        };
        (ActivePopoverSource::DockApp(app_id.to_string()), content)
    };
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };

    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            source,
            anchor,
            Some(monitor_ctx),
            content,
            runtime,
            popovers,
        );
    }
}

/// Opens the frosted-glass Downloads Stack popover above the primary Dock Downloads icon.
/// Directory enumeration executes on a short background worker thread so slow/network paths never
/// stall the UI event loop.
pub fn open_downloads_stack_popover(
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    open_downloads_stack_popover_on_monitor(
        anchor_x_dip,
        PopoverMonitorContext::active_dock(runtime),
        runtime,
        popovers,
    );
}

/// Monitor-aware variant of [`open_downloads_stack_popover`].
pub fn open_downloads_stack_popover_on_monitor(
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    if let Ok(mut ctrl) = popovers.lock()
        && ctrl.active_source == Some(ActivePopoverSource::DockDownloadsStack)
    {
        ctrl.close(runtime);
        return;
    }

    let locale = runtime.locale();
    let folder_override = runtime.downloads_folder_override();
    let rt_bg = Arc::clone(runtime);
    let pop_bg = Arc::clone(popovers);
    crate::os_services::thread_pool::submit_mta(move || {
        let content = build_downloads_stack_content(folder_override.as_deref(), locale);
        let rt_ui = Arc::clone(&rt_bg);
        let pop_ui = Arc::clone(&pop_bg);
        rt_bg.menubar_handle.update(move |_, _| {
            let anchor = PopoverAnchor::AboveDock {
                anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
                dock_top_y_dip: monitor_ctx.dock_top_y_dip,
            };
            if let Ok(mut ctrl) = pop_ui.lock() {
                ctrl.open_or_toggle_on_monitor(
                    ActivePopoverSource::DockDownloadsStack,
                    anchor,
                    Some(monitor_ctx),
                    content,
                    &rt_ui,
                    &pop_ui,
                );
            }
        });
        rt_bg.wake_menubar_surface();
    });
}

/// Opens the localized right-click context menu above the primary Dock Downloads Stack icon.
pub fn open_downloads_stack_context_menu(
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    open_downloads_stack_context_menu_on_monitor(
        anchor_x_dip,
        PopoverMonitorContext::active_dock(runtime),
        runtime,
        popovers,
    );
}

/// Monitor-aware variant of [`open_downloads_stack_context_menu`].
pub fn open_downloads_stack_context_menu_on_monitor(
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    let content = build_downloads_stack_menu_content(runtime.locale());
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            ActivePopoverSource::DockDownloadsStackMenu,
            anchor,
            Some(monitor_ctx),
            content,
            runtime,
            popovers,
        );
    }
}

/// Opens the localized Dock blank-area settings context menu (`Auto-Hide`, `Show Recent Apps`,
/// `Downloads Stack`, `Show Apps Icon`, `Dock Follows Active Display`, `Squircle Icon Tiles`,
/// `Dock Size`, `Magnification`) on the active Dock.
pub fn open_dock_settings_menu(
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    open_dock_settings_menu_on_monitor(
        anchor_x_dip,
        PopoverMonitorContext::active_dock(runtime),
        runtime,
        popovers,
    );
}

/// Monitor-aware variant of [`open_dock_settings_menu`].
pub fn open_dock_settings_menu_on_monitor(
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    let content = build_dock_settings_menu_content(runtime.locale(), runtime);
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            ActivePopoverSource::DockSettings,
            anchor,
            Some(monitor_ctx),
            content,
            runtime,
            popovers,
        );
    }
}

/// Opens the localized right-click context menu above the active Dock Recycle Bin icon.
pub fn open_recycle_bin_context_menu(
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    open_recycle_bin_context_menu_on_monitor(
        anchor_x_dip,
        PopoverMonitorContext::active_dock(runtime),
        runtime,
        popovers,
    );
}

/// Monitor-aware variant of [`open_recycle_bin_context_menu`].
pub fn open_recycle_bin_context_menu_on_monitor(
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    let content = build_recycle_bin_menu_content(runtime.locale(), runtime);
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            ActivePopoverSource::DockRecycleBin,
            anchor,
            Some(monitor_ctx),
            content,
            runtime,
            popovers,
        );
    }
}


fn truncate_menu_label(text: &str, max_chars: usize, locale: UiLocale) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return match locale {
            UiLocale::ZhCn => "未命名窗口".to_string(),
            UiLocale::EnUs => "Untitled Window".to_string(),
        };
    }
    let count = trimmed.chars().count();
    if count <= max_chars {
        trimmed.to_string()
    } else {
        let kept: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{kept}…")
    }
}

