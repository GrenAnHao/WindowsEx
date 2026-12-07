//! Chrome & Containers Page: Live interactive showcase for macOS 27 Window Chrome with semantic
//! Liquid Glass toolbar islands, Traffic Lights, flat 5-tab Inspector Utility Panel, Full-Height
//! Sidebar, focus-exclusive `MacTable` / `MacList` / `MacOutlineView`, `MacSplitView`,
//! `MacGroupedForm` & `MacGroupBox`, and `MacScrollArea` + draggable `MacScrollbar`.

mod build;
mod chrome;
mod data_views;
mod forms;
mod panel_sidebar;
mod scroll;
mod split_view;

pub use build::build;
