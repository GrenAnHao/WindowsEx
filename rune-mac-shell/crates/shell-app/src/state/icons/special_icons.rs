//! Downloads Stack and Recycle Bin Dock utility slot icon caching and async hot-swap.

use std::path::Path;
use std::time::{Duration, Instant};

use rune::Pixels;
use shell_ui::{
    DownloadsStackViewState, MipmapIconHandle, RecycleBinViewState, UiLocale,
    load_straight_rgba_synced,
};
use shell_win32::{
    DOCK_ICON_SIZE, DockIconLookup, RecycleBinStatus, StraightIconRgba, extract_icon_from_path,
    extract_recycle_bin_icon,
};

use super::store::{
    CachedSpecialIcon, DOCK_ICON_RETRY_BACKOFF_MS, DockIconLoadState, UiIconStore,
};

fn record_special_icon_failure(slot: &mut CachedSpecialIcon, label: &str, now: Instant) {
    if slot.load_state == DockIconLoadState::Resolved {
        return;
    }
    slot.load_state = DockIconLoadState::Failed;
    if slot.failed_attempts == 0 {
        shell_win32::log_warn(format!("{label} icon async resolution failed"));
    }
    let idx = (slot.failed_attempts as usize).min(DOCK_ICON_RETRY_BACKOFF_MS.len() - 1);
    slot.next_retry = Some(now + Duration::from_millis(DOCK_ICON_RETRY_BACKOFF_MS[idx]));
    slot.failed_attempts = slot.failed_attempts.saturating_add(1);
}

fn apply_ready_special_slot(
    slot: &mut CachedSpecialIcon,
    icon: Option<StraightIconRgba>,
    label: &str,
    now: Instant,
) -> bool {
    match icon {
        Some(straight) => {
            if load_straight_rgba_synced(
                &slot.pixels,
                &slot.gpu_icon,
                straight.width,
                straight.height,
                straight.pixels,
            ) {
                slot.has_icon = true;
                slot.load_state = DockIconLoadState::Resolved;
                slot.next_retry = None;
                slot.failed_attempts = 0;
                return true;
            }
            record_special_icon_failure(slot, label, now);
            false
        }
        None => {
            record_special_icon_failure(slot, label, now);
            false
        }
    }
}

impl UiIconStore {
    pub(super) fn apply_ready_recycle_icon(
        &self,
        is_empty: bool,
        icon: Option<StraightIconRgba>,
        now: Instant,
    ) -> bool {
        let slot_lock = if is_empty {
            &self.recycle_empty
        } else {
            &self.recycle_full
        };
        let mut guard = slot_lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some(slot) = guard.as_mut() else {
            return false;
        };
        let label = if is_empty {
            "recycle_bin(empty)"
        } else {
            "recycle_bin(full)"
        };
        apply_ready_special_slot(slot, icon, label, now)
    }

    pub(super) fn apply_ready_folder_icon(
        &self,
        key: String,
        icon: Option<StraightIconRgba>,
        now: Instant,
    ) -> bool {
        let mut guard = self
            .downloads_folder_icon
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some((cached_key, slot)) = guard.as_mut() else {
            return false;
        };
        if cached_key != &key {
            return false;
        }
        apply_ready_special_slot(slot, icon, &format!("downloads_folder({key})"), now)
    }

    /// Builds a localized [`DownloadsStackViewState`] caching the native Windows Downloads folder icon.
    pub fn build_downloads_stack_view(
        &self,
        enabled: bool,
        folder_path: Option<&Path>,
        locale: UiLocale,
    ) -> DownloadsStackViewState {
        if !enabled {
            return DownloadsStackViewState {
                enabled: false,
                locale,
                ..DownloadsStackViewState::default()
            };
        }
        let path_str = folder_path
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let loader_opt = self.async_loader();
        let now = Instant::now();
        let mut guard = self
            .downloads_folder_icon
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (pixels, gpu_icon, has_icon) = match guard.as_mut() {
            Some((cached_path, slot)) if cached_path == &path_str => {
                if let (Some(loader), Some(fp)) = (&loader_opt, folder_path)
                    && slot.load_state == DockIconLoadState::Failed
                    && slot.next_retry.is_none_or(|due| now >= due)
                {
                    match loader.resolve_or_enqueue_folder(
                        path_str.clone(),
                        fp,
                        DOCK_ICON_SIZE,
                    ) {
                        DockIconLookup::Hit(straight) => {
                            let ok = load_straight_rgba_synced(
                                &slot.pixels,
                                &slot.gpu_icon,
                                straight.width,
                                straight.height,
                                straight.pixels,
                            );
                            slot.has_icon = ok;
                            if ok {
                                slot.load_state = DockIconLoadState::Resolved;
                                slot.next_retry = None;
                                slot.failed_attempts = 0;
                            }
                        }
                        DockIconLookup::Pending(placeholder) => {
                            if !slot.has_icon {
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
                }
                (slot.pixels.clone(), slot.gpu_icon.clone(), slot.has_icon)
            }
            _ => {
                let pixels = Pixels::new();
                let gpu_icon = MipmapIconHandle::new();
                let (has, load_state) = if let Some(ref loader) = loader_opt {
                    if let Some(fp) = folder_path {
                        match loader.resolve_or_enqueue_folder(
                            path_str.clone(),
                            fp,
                            DOCK_ICON_SIZE,
                        ) {
                            DockIconLookup::Hit(straight) => {
                                let ok = load_straight_rgba_synced(
                                    &pixels,
                                    &gpu_icon,
                                    straight.width,
                                    straight.height,
                                    straight.pixels,
                                );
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
                        }
                    } else {
                        (false, DockIconLoadState::Failed)
                    }
                } else {
                    let ok = folder_path
                        .filter(|p| p.exists())
                        .and_then(|p| extract_icon_from_path(p, DOCK_ICON_SIZE).ok())
                        .is_some_and(|icon| {
                            load_straight_rgba_synced(
                                &pixels,
                                &gpu_icon,
                                icon.width,
                                icon.height,
                                icon.to_straight_rgba(),
                            )
                        });
                    (
                        ok,
                        if ok {
                            DockIconLoadState::Resolved
                        } else {
                            DockIconLoadState::Failed
                        },
                    )
                };
                *guard = Some((
                    path_str.clone(),
                    CachedSpecialIcon {
                        pixels: pixels.clone(),
                        gpu_icon: gpu_icon.clone(),
                        has_icon: has,
                        load_state,
                        next_retry: None,
                        failed_attempts: 0,
                    },
                ));
                (pixels, gpu_icon, has)
            }
        };
        DownloadsStackViewState {
            enabled: true,
            label: String::new(),
            folder_path: path_str,
            icon: pixels,
            gpu_icon,
            has_icon,
            locale,
        }
    }

    /// Builds a localized [`RecycleBinViewState`] using the cached native 256px Windows 11 Recycle Bin icon.
    pub fn build_recycle_bin_view(
        &self,
        status: RecycleBinStatus,
        locale: UiLocale,
    ) -> RecycleBinViewState {
        let loader_opt = self.async_loader();
        let now = Instant::now();
        let slot = if status.is_empty {
            &self.recycle_empty
        } else {
            &self.recycle_full
        };
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        let (pixels, gpu_icon, has_icon) = match guard.as_mut() {
            Some(cached) => {
                if let Some(ref loader) = loader_opt
                    && cached.load_state == DockIconLoadState::Failed
                    && cached.next_retry.is_none_or(|due| now >= due)
                {
                    match loader.resolve_or_enqueue_recycle_bin(status.is_empty, DOCK_ICON_SIZE) {
                        DockIconLookup::Hit(straight) => {
                            let ok = load_straight_rgba_synced(
                                &cached.pixels,
                                &cached.gpu_icon,
                                straight.width,
                                straight.height,
                                straight.pixels,
                            );
                            cached.has_icon = ok;
                            if ok {
                                cached.load_state = DockIconLoadState::Resolved;
                                cached.next_retry = None;
                                cached.failed_attempts = 0;
                            }
                        }
                        DockIconLookup::Pending(placeholder) => {
                            if !cached.has_icon {
                                cached.has_icon = load_straight_rgba_synced(
                                    &cached.pixels,
                                    &cached.gpu_icon,
                                    placeholder.width,
                                    placeholder.height,
                                    placeholder.pixels,
                                );
                            }
                            cached.load_state = DockIconLoadState::Pending;
                        }
                    }
                }
                (cached.pixels.clone(), cached.gpu_icon.clone(), cached.has_icon)
            }
            None => {
                let pixels = Pixels::new();
                let gpu_icon = MipmapIconHandle::new();
                let (has, load_state) = if let Some(ref loader) = loader_opt {
                    match loader.resolve_or_enqueue_recycle_bin(status.is_empty, DOCK_ICON_SIZE) {
                        DockIconLookup::Hit(straight) => {
                            let ok = load_straight_rgba_synced(
                                &pixels,
                                &gpu_icon,
                                straight.width,
                                straight.height,
                                straight.pixels,
                            );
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
                    }
                } else if let Some(icon) = extract_recycle_bin_icon(status.is_empty) {
                    let ok = load_straight_rgba_synced(
                        &pixels,
                        &gpu_icon,
                        icon.width,
                        icon.height,
                        icon.to_straight_rgba(),
                    );
                    (
                        ok,
                        if ok {
                            DockIconLoadState::Resolved
                        } else {
                            DockIconLoadState::Failed
                        },
                    )
                } else {
                    (false, DockIconLoadState::Failed)
                };
                *guard = Some(CachedSpecialIcon {
                    pixels: pixels.clone(),
                    gpu_icon: gpu_icon.clone(),
                    has_icon: has,
                    load_state,
                    next_retry: None,
                    failed_attempts: 0,
                });
                (pixels, gpu_icon, has)
            }
        };

        RecycleBinViewState {
            is_empty: status.is_empty,
            item_count: status.item_count,
            icon: pixels,
            gpu_icon,
            has_icon,
            locale,
        }
    }
}
