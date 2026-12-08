//! Dock, Downloads Stack, and Recycle Bin icon loading, async hot-swap, retry backoff,
//! and catalog-aware Dock item building.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rune::Pixels;
use shell_ui::{
    DockItemState, MipmapIconHandle, RgbaImage, is_virtual_apps_launcher_id,
    load_straight_rgba_synced,
};
use shell_win32::{
    AsyncDockIconLoader, DEFAULT_ICON_SIZE, DOCK_ICON_SIZE, DockAppEntry, DockIconLookup,
    DockIconReadyKind, IconOverrideStore, IconRgba, SpotlightEntry, StraightIconRgba,
    apply_squircle_tile_bleed, build_apps_launcher_icon_bleed, extract_icon_for_app,
    load_custom_icon_from_path,
};

use super::store::{
    CachedDockIcon, DOCK_ICON_RETRY_BACKOFF_MS, DockIconLoadState, UiIconStore,
};

fn dock_icon_style_hash(icon_tiles: bool, custom_override: Option<&Path>) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h ^= u64::from(icon_tiles);
    h = h.wrapping_mul(0x0100_0000_01b3);
    if let Some(p) = custom_override {
        h ^= 0xA5;
        h = h.wrapping_mul(0x0100_0000_01b3);
        for b in p.to_string_lossy().as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    if h == 0 { 1 } else { h }
}

fn dock_icon_source_hash(entry: &DockAppEntry) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let hash_path = |h: &mut u64, tag: u8, path_opt: Option<&Path>| {
        *h ^= u64::from(tag);
        *h = h.wrapping_mul(0x0100_0000_01b3);
        if let Some(p) = path_opt {
            for b in p.to_string_lossy().as_bytes() {
                *h ^= u64::from(b.to_ascii_lowercase());
                *h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
    };
    hash_path(&mut h, 0x11, entry.launch_path.as_deref());
    hash_path(&mut h, 0x22, entry.exe_path.as_deref());
    h ^= u64::from(!entry.hwnds.is_empty());
    h = h.wrapping_mul(0x0100_0000_01b3);
    if entry.launch_path.is_none()
        && entry.exe_path.is_none()
        && let Some(&hwnd) = entry.hwnds.first()
    {
        for b in (hwnd as i64).to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    if h == 0 { 1 } else { h }
}

/// Enriches a [`DockAppEntry`] purely for icon extraction by matching running windows
/// (`launch_path` absent or pointing only to a bare `.exe`) against AppsLauncher's indexed
/// `.lnk` / `.url` / UWP `256x256` icon catalog (using normalized AUMID first, then normalized
/// `exe_path`). Never mutates the caller's original entry used for window clicking/pinning.
fn enrich_dock_entry_from_catalog(
    entry: &DockAppEntry,
    catalog: &[SpotlightEntry],
) -> DockAppEntry {
    let has_shortcut_source = entry.launch_path.as_deref().is_some_and(|lp| {
        lp.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| {
                e.eq_ignore_ascii_case("lnk")
                    || e.eq_ignore_ascii_case("url")
                    || e.eq_ignore_ascii_case("ico")
                    || e.eq_ignore_ascii_case("png")
            })
            || lp
                .to_string_lossy()
                .trim()
                .to_ascii_lowercase()
                .starts_with("shell:")
    });
    if has_shortcut_source || catalog.is_empty() {
        return entry.clone();
    }

    let entry_id_norm = entry.app_id.trim().to_ascii_lowercase();
    let entry_exe_norm = entry
        .exe_path
        .as_deref()
        .map(|p| p.to_string_lossy().replace('/', "\\").trim().to_ascii_lowercase());
    let entry_exe_stem = entry
        .exe_path
        .as_deref()
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !matches!(s.as_str(), "update" | "launcher" | "bootstrapper" | "host"));

    let mut matched: Option<&SpotlightEntry> = None;
    if !entry_id_norm.is_empty() && entry_id_norm.contains(['.', '!']) {
        matched = catalog.iter().find(|se| {
            se.aumid
                .as_deref()
                .is_some_and(|a| a.trim().to_ascii_lowercase() == entry_id_norm)
        });
    }
    if matched.is_none()
        && let Some(ref exe_norm) = entry_exe_norm
    {
        let matches_path = |p: &Path| {
            p.to_string_lossy()
                .replace('/', "\\")
                .trim()
                .eq_ignore_ascii_case(exe_norm)
        };
        matched = catalog.iter().find(|se| {
            se.icon_path.as_deref().is_some_and(matches_path)
                || se.launch_path.as_deref().is_some_and(matches_path)
        });
    }
    if matched.is_none()
        && let Some(ref stem) = entry_exe_stem
    {
        matched = catalog.iter().find(|se| {
            let icon_or_launch = se.icon_path.as_deref().or(se.launch_path.as_deref());
            icon_or_launch.is_some_and(|p| {
                let is_shortcut = p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    e.eq_ignore_ascii_case("lnk")
                        || e.eq_ignore_ascii_case("url")
                        || e.eq_ignore_ascii_case("ico")
                });
                is_shortcut
                    && (se
                        .title
                        .trim()
                        .to_ascii_lowercase()
                        .replace(' ', "")
                        == *stem
                        || p.file_stem()
                            .and_then(|s| s.to_str())
                            .is_some_and(|s| s.to_ascii_lowercase().replace(' ', "") == *stem))
            })
        });
    }

    let Some(hit) = matched else {
        return entry.clone();
    };

    let mut enriched = entry.clone();
    if let Some(best_path) = hit.icon_path.as_ref().or(hit.launch_path.as_ref()) {
        enriched.launch_path = Some(best_path.clone());
    } else if let Some(ref aumid) = hit.aumid
        && !aumid.trim().is_empty()
    {
        enriched.launch_path = Some(PathBuf::from(format!(r"shell:AppsFolder\{}", aumid.trim())));
    }
    enriched
}

fn resolve_dock_entry_icon_rgba(
    entry: &DockAppEntry,
    icon_tiles: bool,
    custom_override: Option<&Path>,
) -> Option<IconRgba> {
    if let Some(custom_path) = custom_override
        && let Ok(custom_icon) = load_custom_icon_from_path(custom_path, DOCK_ICON_SIZE)
    {
        return Some(custom_icon);
    }
    if is_virtual_apps_launcher_id(&entry.app_id) {
        return Some(build_apps_launcher_icon_bleed(DOCK_ICON_SIZE));
    }
    let extract_px = if icon_tiles {
        DEFAULT_ICON_SIZE
    } else {
        DOCK_ICON_SIZE
    };
    let raw = extract_icon_for_app(entry, extract_px).ok()?;
    if icon_tiles {
        Some(apply_squircle_tile_bleed(&raw, DOCK_ICON_SIZE))
    } else {
        Some(raw)
    }
}

fn dock_icon_retry_due(retry: &HashMap<String, (Instant, u32)>, app_id: &str, now: Instant) -> bool {
    retry.get(app_id).is_none_or(|(due, _)| now >= *due)
}

fn note_dock_icon_result(
    retry: &mut HashMap<String, (Instant, u32)>,
    entry: &DockAppEntry,
    resolved: bool,
    now: Instant,
) {
    if resolved {
        retry.remove(&entry.app_id);
        return;
    }
    let attempts = retry.get(&entry.app_id).map_or(0, |(_, n)| *n);
    if attempts == 0 {
        shell_win32::log_warn(format!(
            "dock icon unresolved title='{}' app_id='{}' exe={:?} launch={:?} hwnds={}",
            entry.title,
            entry.app_id,
            entry.exe_path,
            entry.launch_path,
            entry.hwnds.len()
        ));
    }
    let idx = (attempts as usize).min(DOCK_ICON_RETRY_BACKOFF_MS.len() - 1);
    let next = now + Duration::from_millis(DOCK_ICON_RETRY_BACKOFF_MS[idx]);
    retry.insert(entry.app_id.clone(), (next, attempts.saturating_add(1)));
}

fn note_async_dock_failure(
    retry: &mut HashMap<String, (Instant, u32)>,
    app_id: &str,
    now: Instant,
) {
    let attempts = retry.get(app_id).map_or(0, |(_, n)| *n);
    if attempts == 0 {
        shell_win32::log_warn(format!(
            "dock icon async resolution failed app_id='{app_id}'"
        ));
    }
    let idx = (attempts as usize).min(DOCK_ICON_RETRY_BACKOFF_MS.len() - 1);
    let next = now + Duration::from_millis(DOCK_ICON_RETRY_BACKOFF_MS[idx]);
    retry.insert(app_id.to_string(), (next, attempts.saturating_add(1)));
}

struct DockIconCaches<'a> {
    map: &'a mut HashMap<String, CachedDockIcon>,
    fb: &'a mut HashMap<String, RgbaImage>,
    retry: &'a mut HashMap<String, (Instant, u32)>,
    now: Instant,
}

struct DockSlotResolveCtx<'a> {
    entry: &'a DockAppEntry,
    effective_entry: &'a DockAppEntry,
    icon_tiles: bool,
    custom_path: Option<&'a Path>,
    style_hash: u64,
    source_hash: u64,
}

fn record_dock_fallback_rgba(
    fb: &mut HashMap<String, RgbaImage>,
    app_id: &str,
    width: u32,
    height: u32,
    pixels: &[u8],
) {
    if let Some(img) = RgbaImage::new(width, height, pixels.to_vec()) {
        fb.insert(app_id.to_string(), img);
    }
}

fn resolve_dock_slot_async(
    loader: &AsyncDockIconLoader,
    caches: &mut DockIconCaches<'_>,
    ctx: &DockSlotResolveCtx<'_>,
) -> (Pixels, MipmapIconHandle, bool) {
    let DockSlotResolveCtx {
        entry,
        effective_entry,
        icon_tiles,
        custom_path,
        style_hash,
        source_hash,
    } = *ctx;
    match caches.map.get_mut(&entry.app_id) {
        Some(slot) => {
            let style_changed = slot.style_hash != style_hash;
            let source_changed = slot.source_hash != source_hash;
            let retry_failed = !style_changed
                && slot.load_state == DockIconLoadState::Failed
                && (source_changed || dock_icon_retry_due(caches.retry, &entry.app_id, caches.now));
            let re_enrich_pending =
                !style_changed && slot.load_state == DockIconLoadState::Pending && source_changed;
            if style_changed || retry_failed || re_enrich_pending {
                match loader.resolve_or_enqueue_app(
                    effective_entry,
                    DOCK_ICON_SIZE,
                    icon_tiles,
                    custom_path,
                    style_hash,
                ) {
                    DockIconLookup::Hit(straight) => {
                        record_dock_fallback_rgba(
                            caches.fb,
                            &entry.app_id,
                            straight.width,
                            straight.height,
                            &straight.pixels,
                        );
                        let ok = load_straight_rgba_synced(
                            &slot.pixels,
                            &slot.gpu_icon,
                            straight.width,
                            straight.height,
                            straight.pixels,
                        );
                        slot.has_icon = ok;
                        slot.load_state = if ok {
                            DockIconLoadState::Resolved
                        } else {
                            DockIconLoadState::Failed
                        };
                        note_dock_icon_result(caches.retry, entry, ok, caches.now);
                    }
                    DockIconLookup::Pending(placeholder) => {
                        if style_changed {
                            caches.fb.remove(&entry.app_id);
                        }
                        if style_changed || !slot.has_icon {
                            slot.has_icon = load_straight_rgba_synced(
                                &slot.pixels,
                                &slot.gpu_icon,
                                placeholder.width,
                                placeholder.height,
                                placeholder.pixels,
                            );
                        }
                        slot.load_state = DockIconLoadState::Pending;
                    }
                }
                slot.style_hash = style_hash;
                slot.source_hash = source_hash;
            }
            (slot.pixels.clone(), slot.gpu_icon.clone(), slot.has_icon)
        }
        None => {
            let pixels = Pixels::new();
            let gpu_icon = MipmapIconHandle::new();
            let (has, load_state) = match loader.resolve_or_enqueue_app(
                effective_entry,
                DOCK_ICON_SIZE,
                icon_tiles,
                custom_path,
                style_hash,
            ) {
                DockIconLookup::Hit(straight) => {
                    record_dock_fallback_rgba(
                        caches.fb,
                        &entry.app_id,
                        straight.width,
                        straight.height,
                        &straight.pixels,
                    );
                    let ok = load_straight_rgba_synced(
                        &pixels,
                        &gpu_icon,
                        straight.width,
                        straight.height,
                        straight.pixels,
                    );
                    note_dock_icon_result(caches.retry, entry, ok, caches.now);
                    (
                        ok,
                        if ok {
                            DockIconLoadState::Resolved
                        } else {
                            DockIconLoadState::Failed
                        },
                    )
                }
                DockIconLookup::Pending(placeholder) => (
                    load_straight_rgba_synced(
                        &pixels,
                        &gpu_icon,
                        placeholder.width,
                        placeholder.height,
                        placeholder.pixels,
                    ),
                    DockIconLoadState::Pending,
                ),
            };
            caches.map.insert(
                entry.app_id.clone(),
                CachedDockIcon {
                    pixels: pixels.clone(),
                    gpu_icon: gpu_icon.clone(),
                    has_icon: has,
                    load_state,
                    style_hash,
                    source_hash,
                },
            );
            (pixels, gpu_icon, has)
        }
    }
}

fn resolve_dock_slot_sync(
    caches: &mut DockIconCaches<'_>,
    ctx: &DockSlotResolveCtx<'_>,
) -> (Pixels, MipmapIconHandle, bool) {
    let DockSlotResolveCtx {
        entry,
        effective_entry,
        icon_tiles,
        custom_path,
        style_hash,
        source_hash,
    } = *ctx;
    match caches.map.get_mut(&entry.app_id) {
        Some(slot) => {
            let style_changed = slot.style_hash != style_hash;
            let retry_failed = !style_changed
                && slot.load_state != DockIconLoadState::Resolved
                && dock_icon_retry_due(caches.retry, &entry.app_id, caches.now);
            if style_changed || retry_failed {
                let ok = if let Some(icon) =
                    resolve_dock_entry_icon_rgba(effective_entry, icon_tiles, custom_path)
                {
                    let straight = icon.to_straight_rgba();
                    record_dock_fallback_rgba(
                        caches.fb,
                        &entry.app_id,
                        icon.width,
                        icon.height,
                        &straight,
                    );
                    load_straight_rgba_synced(
                        &slot.pixels,
                        &slot.gpu_icon,
                        icon.width,
                        icon.height,
                        straight,
                    )
                } else {
                    caches.fb.remove(&entry.app_id);
                    false
                };
                slot.has_icon = ok;
                slot.load_state = if ok {
                    DockIconLoadState::Resolved
                } else {
                    DockIconLoadState::Failed
                };
                slot.style_hash = style_hash;
                slot.source_hash = source_hash;
                note_dock_icon_result(caches.retry, entry, ok, caches.now);
            }
            (slot.pixels.clone(), slot.gpu_icon.clone(), slot.has_icon)
        }
        None => {
            let pixels = Pixels::new();
            let gpu_icon = MipmapIconHandle::new();
            let has = if let Some(icon) =
                resolve_dock_entry_icon_rgba(effective_entry, icon_tiles, custom_path)
            {
                let straight = icon.to_straight_rgba();
                record_dock_fallback_rgba(
                    caches.fb,
                    &entry.app_id,
                    icon.width,
                    icon.height,
                    &straight,
                );
                load_straight_rgba_synced(&pixels, &gpu_icon, icon.width, icon.height, straight)
            } else {
                false
            };
            caches.map.insert(
                entry.app_id.clone(),
                CachedDockIcon {
                    pixels: pixels.clone(),
                    gpu_icon: gpu_icon.clone(),
                    has_icon: has,
                    load_state: if has {
                        DockIconLoadState::Resolved
                    } else {
                        DockIconLoadState::Failed
                    },
                    style_hash,
                    source_hash,
                },
            );
            note_dock_icon_result(caches.retry, entry, has, caches.now);
            (pixels, gpu_icon, has)
        }
    }
}

impl UiIconStore {
    fn apply_ready_app_icon(
        &self,
        app_id: String,
        style_hash: u64,
        icon: Option<StraightIconRgba>,
        now: Instant,
    ) -> bool {
        let mut map = self.dock_pixels.lock().unwrap_or_else(|e| e.into_inner());
        let Some(slot) = map.get_mut(&app_id) else {
            return false;
        };
        if slot.style_hash != style_hash {
            return false;
        }
        match icon {
            Some(straight) => {
                if let Some(img) =
                    RgbaImage::new(straight.width, straight.height, straight.pixels.clone())
                {
                    self.dock_fallback_rgba
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(app_id.clone(), img);
                }
                if load_straight_rgba_synced(
                    &slot.pixels,
                    &slot.gpu_icon,
                    straight.width,
                    straight.height,
                    straight.pixels,
                ) {
                    slot.has_icon = true;
                    slot.load_state = DockIconLoadState::Resolved;
                    let mut retry = self
                        .dock_icon_retry
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    retry.remove(&app_id);
                    return true;
                } else if slot.load_state != DockIconLoadState::Resolved {
                    slot.load_state = DockIconLoadState::Failed;
                    let mut retry = self
                        .dock_icon_retry
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    note_async_dock_failure(&mut retry, &app_id, now);
                }
            }
            None => {
                if slot.load_state != DockIconLoadState::Resolved {
                    slot.load_state = DockIconLoadState::Failed;
                    let mut retry = self
                        .dock_icon_retry
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    note_async_dock_failure(&mut retry, &app_id, now);
                }
            }
        }
        false
    }

    /// Drains all completed background icons from [`AsyncDockIconLoader`] and hot-swaps their
    /// shared `rune::Pixels` textures in place (`0` layout churn, `< 1 ms`). Returns `true` if any
    /// texture changed and Dock should redraw.
    pub fn drain_async_dock_icons(&self) -> bool {
        let Some(loader) = self.async_loader() else {
            return false;
        };
        let ready = loader.drain_ready();
        if ready.is_empty() {
            return false;
        }
        let now = Instant::now();
        let mut updated = false;
        for item in ready {
            updated |= match item.kind {
                DockIconReadyKind::App { app_id, style_hash } => {
                    self.apply_ready_app_icon(app_id, style_hash, item.icon, now)
                }
                DockIconReadyKind::RecycleBin { is_empty } => {
                    self.apply_ready_recycle_icon(is_empty, item.icon, now)
                }
                DockIconReadyKind::Folder { key } => {
                    self.apply_ready_folder_icon(key, item.icon, now)
                }
            };
        }
        updated
    }

    /// Builds [`DockItemState`] entries with cached `128x128` straight-alpha RGBA icons,
    /// pruning closed unpinned applications so `dock_pixels` stays strictly bounded to active slots.
    #[allow(dead_code)]
    pub fn build_dock_items(&self, entries: &[DockAppEntry]) -> Vec<DockItemState> {
        self.build_dock_items_with_options(entries, false, None)
    }

    /// Builds [`DockItemState`] entries honoring `icon_tiles`, optional per-app [`IconOverrideStore`],
    /// and an optional AppsLauncher [`SpotlightEntry`] catalog slice so unpinned running windows match
    /// high-res `.lnk` / `.url` / UWP `256x256` icon sources ahead of `.exe` / `WM_GETICON`.
    pub fn build_dock_items_with_options(
        &self,
        entries: &[DockAppEntry],
        icon_tiles: bool,
        overrides: Option<&IconOverrideStore>,
    ) -> Vec<DockItemState> {
        self.build_dock_items_with_options_and_catalog(entries, icon_tiles, overrides, &[])
    }

    /// Catalog-aware variant of [`Self::build_dock_items_with_options`].
    pub fn build_dock_items_with_options_and_catalog(
        &self,
        entries: &[DockAppEntry],
        icon_tiles: bool,
        overrides: Option<&IconOverrideStore>,
        catalog: &[SpotlightEntry],
    ) -> Vec<DockItemState> {
        let loader_opt = self.async_loader();
        let mut map = self.dock_pixels.lock().unwrap_or_else(|e| e.into_inner());
        let mut fb = self
            .dock_fallback_rgba
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut retry = self
            .dock_icon_retry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut caches = DockIconCaches {
            map: &mut map,
            fb: &mut fb,
            retry: &mut retry,
            now: Instant::now(),
        };
        let items: Vec<DockItemState> = entries
            .iter()
            .map(|entry| {
                let enriched_entry;
                let effective_entry = if catalog.is_empty() {
                    entry
                } else {
                    enriched_entry = enrich_dock_entry_from_catalog(entry, catalog);
                    &enriched_entry
                };
                let custom_path = overrides.and_then(|s| s.get(&entry.app_id));
                let style_hash = dock_icon_style_hash(icon_tiles, custom_path);
                let source_hash = dock_icon_source_hash(effective_entry);
                let ctx = DockSlotResolveCtx {
                    entry,
                    effective_entry,
                    icon_tiles,
                    custom_path,
                    style_hash,
                    source_hash,
                };
                let (pixels, gpu_icon, has_icon) = if let Some(ref loader) = loader_opt {
                    resolve_dock_slot_async(loader, &mut caches, &ctx)
                } else {
                    resolve_dock_slot_sync(&mut caches, &ctx)
                };

                let is_virtual_apps = is_virtual_apps_launcher_id(&entry.app_id);
                DockItemState {
                    app_id: entry.app_id.clone(),
                    title: entry.title.clone(),
                    is_pinned: entry.is_pinned,
                    is_running: if is_virtual_apps { false } else { entry.is_running },
                    is_background_tray_resident: false,
                    is_active: if is_virtual_apps { false } else { entry.is_active },
                    is_flashing: if is_virtual_apps { false } else { entry.is_flashing },
                    unread_count: if is_virtual_apps { 0 } else { entry.unread_count },
                    icon: pixels,
                    gpu_icon,
                    has_icon,
                    window_count: if is_virtual_apps { 0 } else { entry.windows.len() },
                }
            })
            .collect();

        if !map.is_empty() {
            map.retain(|k, _| entries.iter().any(|e| &e.app_id == k));
        }
        if !fb.is_empty() {
            fb.retain(|k, _| entries.iter().any(|e| &e.app_id == k));
        }
        if !retry.is_empty() {
            retry.retain(|k, _| entries.iter().any(|e| &e.app_id == k));
        }
        items
    }
}
