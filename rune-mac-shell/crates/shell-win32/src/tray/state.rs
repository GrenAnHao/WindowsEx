//! Multi-tier live tray state reconciliation across `tray_tap.dll`, `Shell_TrayWnd` proxy,
//! `ITrayNotify` / `ToolbarWindow32`, and `NotifyIconSettings`, split by responsibility.
//!
//! - [`model`]: state/record structs, GUID/ID helpers, and pure `NIM_DELETE` / pruning predicates.
//! - [`matching`]: identity tokens, tombstones, NIS dedup context, seed retirement, and merging.
//! - [`tap`]: real-time `tray_tap.dll` `Shell_NotifyIconW` event ingestion and crash eviction.
//! - [`proxy`]: `Shell_TrayWnd` `WM_COPYDATA` proxy ingestion and ghost-hold/visual state.
//! - [`notify`]: `INotificationCb` COM callback ingestion (`upsert_from_notify`).
//! - [`liveness`]: NIS liveness checks, visual timer progression, blink clears, and local overrides.
//! - [`commit`]: multi-source snapshot reconciliation, promotion enrichment, and commit.

mod commit;
mod liveness;
mod matching;
mod model;
mod notify;
mod proxy;
mod tap;

pub(crate) use model::{NisDeleteEvictionInput, nis_delete_evicts_row};
pub(in crate::tray) use model::{
    LocalTrayLayoutEntry, ProxyRectIdentity, TrayChangeCallback, TrayClearBlinkTarget, TrayState,
    format_guid, make_tray_id,
};
#[cfg(test)]
pub(in crate::tray) use model::{
    ProxyTrayRecord, ProxyVisualState, should_prune_proxy_record, update_proxy_explorer_sync_state,
};

#[cfg(test)]
use std::collections::{HashMap, HashSet};
#[cfg(test)]
use std::sync::{Arc, Mutex, RwLock};
#[cfg(test)]
use windows::Win32::UI::Shell::NOTIFYICON_VERSION_4;
#[cfg(test)]
use super::core::TrayScanner;
#[cfg(test)]
use super::enumerate::NisItemMeta;
#[cfg(test)]
use super::tap_protocol::{
    TAP_NIF_ICON, TAP_NIF_INFO, TAP_NIF_MESSAGE, TAP_NIF_STATE, TAP_NIF_TIP, TAP_NIM_ADD,
    TAP_NIM_DELETE, TAP_NIM_MODIFY, TAP_NIM_SETVERSION, TAP_NIS_HIDDEN, TapNotifyIcon,
};
#[cfg(test)]
use super::types::{BLANK_FRAME_HASH, TrayIconEntry};

#[cfg(test)]
#[path = "tests/tap_state_tests.rs"]
mod tap_state_tests;
