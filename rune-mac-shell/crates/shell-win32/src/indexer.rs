//! Spotlight Application Indexer, Fuzzy Search Scorer, Safe Recursive-Descent Calculator,
//! and Win32 Unicode Clipboard Writer.

mod calculator;
mod categories;
mod clipboard;
mod commands;
mod filter;
mod fuzzy;
mod ranking;
mod roots;
mod scanner;
mod spotlight_indexer;
#[cfg(test)]
mod tests;

pub use calculator::evaluate_calculator;
pub use categories::{AppCategory, SpotlightEntry, SpotlightItemKind, classify_app_category};
pub use clipboard::{
    clipboard_sequence_number, copy_text_to_clipboard, try_read_clipboard_text_preview,
};
pub use commands::{
    CMD_EMPTY_RECYCLE_BIN, CMD_LOCK_SCREEN, CMD_QUIT_SHELL, CMD_SLEEP, CMD_SYSTEM_SETTINGS,
    CMD_TASK_MANAGER, CMD_TOGGLE_DOCK_AUTOHIDE, CMD_TOGGLE_LANGUAGE, builtin_commands,
    builtin_commands_for_locale, builtin_commands_localized, score_builtin_command_query,
};
pub use filter::{is_supported_launch_url, normalize_shortcut_arguments};
pub use fuzzy::{extract_pinyin_initials, fuzzy_score};
pub use ranking::filter_and_rank_apps;
pub use roots::{AppScanRoot, DEFAULT_SPOTLIGHT_SCAN_DELAY_MS, ScanRootKind};
pub use scanner::scan_app_roots;
pub use spotlight_indexer::SpotlightIndexer;

#[cfg(test)]
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::time::{Duration, Instant};

#[cfg(test)]
use crate::window_tracker::RunningWindowInfo;
#[cfg(test)]
use ranking::{rank_spotlight_results, rank_spotlight_results_localized};
