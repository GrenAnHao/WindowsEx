//! Primary and per-monitor secondary `MenuBar` compositor attachments, title-capture hit
//! regions, and dynamic `SecondaryMenuBarHost` lifecycle management.

mod attach;
mod hit_test;
mod secondary_host;
mod state;

pub(crate) use self::secondary_host::{
    SecondaryMenuBarHost, secondary_menubar_compositor_for_monitor,
};
pub(crate) use self::state::{MENUBAR_COMPOSITOR_SLOT, MenuBarCompositorState};
