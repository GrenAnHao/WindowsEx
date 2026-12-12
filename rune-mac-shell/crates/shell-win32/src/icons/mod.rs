//! High-DPI `256x256` Icon Extractor and thread-safe `IconCache`.
//!
//! Primary path: `SHCreateItemFromParsingName` -> `IShellItemImageFactory::GetImage`
//! (`SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY`) -> `GetDIBits` top-down 32bpp BGRA ->
//! premultiplied RGBA8.
//!
//! Shell-backed tiers (the same sources Explorer's Start menu / taskbar use):
//! `shell:AppsFolder\<AUMID>` via `IShellItemImageFactory` for any AppUserModelID (packaged or
//! desktop apps that registered an explicit AUMID through their Start-menu shortcut).
//!
//! Fallback path: `SendMessageTimeoutW(WM_GETICON, ICON_BIG / ICON_SMALL2 / ICON_SMALL)` ->
//! `InternalGetWindowIcon` (message-free, UIPI-proof for elevated windows) ->
//! `GetClassLongPtrW(GCLP_HICON / GCLP_HICONSM)` -> `GetIconInfo` + `GetDIBits` with full
//! RAII GDI object cleanup (zero handle leaks).

mod extract;
mod normalize;
#[cfg(test)]
mod tests;
mod tile_and_cache;

pub use extract::{
    AppExecLinkTarget, UrlShortcutFields, decode_largest_ico_or_image_bytes, expand_env_strings,
    extract_icon_for_app, extract_icon_for_shortcut, extract_icon_from_apps_folder,
    extract_icon_from_hwnd, extract_icon_from_path, extract_uwp_unplated_icon,
    normalize_shell_parsing_path, parse_app_exec_link_buffer, parse_url_icon_location,
    parse_url_shortcut_fields, resolve_app_exec_alias, resolve_squirrel_wrapper_targets,
    select_best_mrt_logo_candidate,
};
pub(crate) use extract::{
    decode_hicon_3state, decode_hicon_with_fallback, extract_tray_stage_c_fallback_icon,
    hicon_to_rgba, icon_has_visible_alpha_above, looks_like_aumid,
    raw_icon_opaque_max_dim as opaque_max_dim_for_icon,
};
pub use normalize::{
    DEFAULT_ICON_SIZE, DEFAULT_PLACEHOLDER_ICON_SIZE, DOCK_ICON_SIZE, IconRgba,
    SPOTLIGHT_ICON_SIZE, SQUIRCLE_EXPONENT, StraightIconRgba, WM_GETICON_TIMEOUT_MS,
    bgra_to_premultiplied_rgba, decode_dual_bg_premultiplied_rgba, downscale_2x2_box_rgba,
    downscale_icon_rgba_fast, normalize_icon_to_square, pad_rgba_to_square,
};
pub use tile_and_cache::{
    IconCache, NormalizedIconBatchOutput, RawIconBatchItem, apply_squircle_tile,
    apply_squircle_tile_bleed, build_apps_launcher_icon, build_apps_launcher_icon_bleed,
    build_default_placeholder_folder_icon, build_default_placeholder_icon,
    build_icon_mipmap_chain, default_placeholder_app_icon, default_placeholder_app_icon_straight,
    default_placeholder_folder_icon_straight, default_placeholder_recycle_bin_icon_straight,
    fit_custom_icon, load_custom_icon_from_path, normalize_icons_batch_parallel, pick_icon_file,
};

#[cfg(test)]
#[allow(unused_imports)]
use extract::{
    finalize_app_icon, parse_manifest_square44_logo, parse_squirrel_app_version_key,
    parse_u32_after_marker, paths_match_ascii_ci, raw_icon_opaque_max_dim,
};
#[cfg(test)]
#[allow(unused_imports)]
use normalize::{
    NORMALIZE_OPAQUE_ALPHA_THRESHOLD, NORMALIZE_SMALL_GLYPH_MAX_PX, NORMALIZE_SQUIRCLE_BOX_PX,
    PixelBBox, collapse_nearest_upscale, find_opaque_bbox, shell_item_bgra_to_premultiplied_rgba,
};
#[cfg(test)]
#[allow(unused_imports)]
use tile_and_cache::{
    hsv_to_rgb, rgb_to_hsv, sample_dominant_hue_deg, squircle_pixel_coverage,
    squircle_signed_dist_px,
};
