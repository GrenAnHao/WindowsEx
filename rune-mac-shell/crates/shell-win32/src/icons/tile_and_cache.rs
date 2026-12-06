mod batch_and_cache;
mod custom_icon;
mod procedural_icons;
mod squircle_math;
mod squircle_tile;

pub use batch_and_cache::{
    IconCache, NormalizedIconBatchOutput, RawIconBatchItem, build_icon_mipmap_chain,
    normalize_icons_batch_parallel,
};
pub use custom_icon::{fit_custom_icon, load_custom_icon_from_path, pick_icon_file};
pub use procedural_icons::{
    build_apps_launcher_icon, build_apps_launcher_icon_bleed,
    build_default_placeholder_folder_icon, build_default_placeholder_icon,
    default_placeholder_app_icon, default_placeholder_app_icon_straight,
    default_placeholder_folder_icon_straight, default_placeholder_recycle_bin_icon_straight,
};
pub use squircle_tile::{apply_squircle_tile, apply_squircle_tile_bleed};

pub(in crate::icons) use squircle_math::squircle_signed_dist_px;

#[cfg(test)]
pub(in crate::icons) use squircle_math::{
    hsv_to_rgb, rgb_to_hsv, sample_dominant_hue_deg, squircle_pixel_coverage,
};
