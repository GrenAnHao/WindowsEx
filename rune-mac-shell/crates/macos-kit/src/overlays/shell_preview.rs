//! Pure-Rune (ZERO Win32) macOS 27.0.2 `MacMenuBarPreview` and `MacDockPreview`.
//!
//! Aligned with Figma Track 1 `Product Bezels` (`T1-P0-05`, `T1-P2-05`) and Track 3 `Menu Bar` /
//! `Dock` (`T3-P0-13`, `T3-P2-03`):
//! - `MacMenuBarPreview`: official `45pt` (`Notch45`) template featuring the floating PROLED XDR
//!   camera pill (`59.0×32.0pt, y = 8.0, r = 16.0`), zero inter-item gap (`gap = 0.0`), `App Name`
//!   `FONT_WEIGHT_HEAVY (860)`, `h = 25pt r = 100pt` full-capsule selection pills, plus an
//!   explicit non-notch `Desktop28` (`28pt`) external-display extension.
//! - `MacDockPreview`: `55pt` Liquid Glass Dock (`apply_liquid_glass_dock`, `r = 15.0pt`,
//!   `gap = 9.0pt`, `pad_x = 8.0pt`, `pad_bottom = 4.0pt`), `36×47` slots, full cosine-bell
//!   fisheye magnification strictly on icons while keeping `4×4` running dots pinned on a flat
//!   bottom baseline.

mod dock_state;
mod dock_view;
mod menubar;

pub use dock_state::{
    DOCK_PREVIEW_DOT_GAP_DIP, DOCK_PREVIEW_FISHEYE_RADIUS_DIP, DOCK_PREVIEW_ICON_GAP_DIP,
    DOCK_PREVIEW_ICON_SIZE_DIP, DOCK_PREVIEW_MAX_SCALE, DOCK_PREVIEW_PAD_BOTTOM_DIP,
    DOCK_PREVIEW_PAD_X_DIP, DockPreviewItem, DockPreviewSlotTransform, DockPreviewState,
    compute_dock_preview_fisheye, cosine_bell_weight,
};
pub use dock_view::MacDockPreview;
pub use menubar::{
    MENUBAR_POLARITY_LUMA_HIGH, MENUBAR_POLARITY_LUMA_LOW, MENUBAR_PROLED_PILL_H_DIP,
    MENUBAR_PROLED_PILL_RADIUS_DIP, MENUBAR_PROLED_PILL_W_DIP, MENUBAR_PROLED_PILL_Y_DIP,
    MacMenuBarPreview, MenuBarHeightMode, MenuBarPolarity, MenuBarPolarityState,
    next_menubar_polarity_for_luma,
};

#[cfg(test)]
mod tests;
