//! Extracted `shell-app` orchestration modules: compositor attachments, tray hover
//! state machine, startup bootstrap & snapshot scenes, live background event loops, and
//! RAII safety/teardown guards.

pub(crate) mod bootstrap;
pub(crate) mod dock_compositor;
pub(crate) mod event_loop;
pub(crate) mod home_indicator_host;
pub(crate) mod menubar_compositor;
pub(crate) mod safety;
pub(crate) mod tray_hover;
