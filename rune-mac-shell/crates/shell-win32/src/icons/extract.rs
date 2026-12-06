mod hwnd_and_tray;
mod path_and_url;
mod shortcuts_and_app;
mod uwp_and_alias;
mod wic_and_pe;

pub use path_and_url::{
    UrlShortcutFields, expand_env_strings, normalize_shell_parsing_path, parse_url_icon_location,
    parse_url_shortcut_fields,
};
pub use shortcuts_and_app::{
    extract_icon_for_app, extract_icon_for_shortcut, extract_icon_from_apps_folder,
    extract_icon_from_path, resolve_squirrel_wrapper_targets,
};
pub use uwp_and_alias::{
    AppExecLinkTarget, extract_uwp_unplated_icon, parse_app_exec_link_buffer,
    resolve_app_exec_alias, select_best_mrt_logo_candidate,
};
pub use wic_and_pe::decode_largest_ico_or_image_bytes;

pub use hwnd_and_tray::extract_icon_from_hwnd;

pub(crate) use hwnd_and_tray::{
    decode_hicon_3state, decode_hicon_with_fallback, extract_tray_stage_c_fallback_icon,
    hicon_to_rgba, icon_has_visible_alpha_above,
};
pub(crate) use uwp_and_alias::looks_like_aumid;
pub(crate) use wic_and_pe::raw_icon_opaque_max_dim;

#[cfg(test)]
pub(in crate::icons) use path_and_url::paths_match_ascii_ci;
#[cfg(test)]
pub(in crate::icons) use shortcuts_and_app::parse_squirrel_app_version_key;
#[cfg(test)]
pub(in crate::icons) use uwp_and_alias::{parse_manifest_square44_logo, parse_u32_after_marker};
#[cfg(test)]
pub(in crate::icons) use wic_and_pe::finalize_app_icon;
